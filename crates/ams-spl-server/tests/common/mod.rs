// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A secure monitor and a security engine, and a server on top of them.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use ams_crypto::bignum::{self, Modulus};
use ams_crypto::{Aes128, BlockCipher, CbcDecryptor, Cmac as CmacContext, Ctr, Sha256, oaep};
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_os::{MEMORY_PAGE_SIZE, set_target_firmware};
use ams_results::{Error, spl};
use ams_sf::{Interface, Object, ObjectPool, ServerManager, Session, TargetFirmware};
use ams_smc::{CipherMode, ConfigItem, DeviceUniqueDataMode, Function, StorageKeyMode};
use ams_spl::smc::{Registers, SecureMonitor};
use ams_spl::{KeySource, Service as Kind, Spl};
use ams_spl_server::{EngineMemory, KeySources, Platform, SecureMonitorManager, Service, limits};
use ams_svc::MemoryPermission;
use ams_svc_user::simulation;

const INTERRUPT: i32 = 44;
const PHYSICAL_SLOTS: usize = 6;
/// Encrypts the keys that leave the monitor.
const SEAL: [u8; 16] = *b"seal of the fake";
const DEVICE_ID: [u8; 8] = *b"console1";

pub const KEY_SOURCES: KeySources = KeySources {
    key_generation: KeySource(*b"key generation.."),
    aes_key_decryption: KeySource(*b"key decryption.."),
};

type Block = [u8; 16];

pub fn encrypt(key: Block, mut block: Block) -> Block {
    Aes128::new(&key).encrypt_block(&mut block);
    block
}

pub fn decrypt(key: Block, block: Block) -> Block {
    let mut blocks = [block];
    CbcDecryptor::new(Aes128::new(&key), &[0; 16]).decrypt_blocks(&mut blocks);
    blocks[0]
}

pub fn ctr(key: Block, iv: Block, data: &[u8]) -> Vec<u8> {
    let mut data = data.to_vec();
    Ctr::new(Aes128::new(&key), &iv).apply(&mut data);
    data
}

fn mix(source: Block, first: u32, second: u32) -> Block {
    let options = u128::from(first) << 32 | u128::from(second);
    (u128::from_be_bytes(source) ^ options).to_be_bytes()
}

/// Returns the key that the engine uses for an access key and a source.
pub fn final_key(access_key: Block, source: Block) -> Block {
    decrypt(decrypt(SEAL, access_key), source)
}

/// Makes data that only this console can decrypt.
pub fn wrap(access_key: Block, source: Block, iv: Block, data: &[u8]) -> Vec<u8> {
    let key = final_key(access_key, source);
    let plain = [data, &[0; 8], &DEVICE_ID].concat();
    let encrypted = ctr(key, iv, &plain);
    let mac = CmacContext::mac(Aes128::new(&key), &plain);
    [&iv[..], &encrypted, &mac].concat()
}

fn unwrap(key: Block, data: &[u8]) -> Result<Vec<u8>, u32> {
    let (iv, rest) = data.split_first_chunk().ok_or(2u32)?;
    let (encrypted, mac) = rest.split_last_chunk::<16>().ok_or(2u32)?;
    let plain = ctr(key, *iv, encrypted);
    if CmacContext::mac(Aes128::new(&key), &plain) != *mac {
        return Err(2);
    }
    let plain = plain.strip_suffix(&DEVICE_ID).ok_or(2u32)?;
    Ok(plain[..plain.len() - 8].to_vec())
}

pub fn power(base: &[u8], exponent: &[u8], modulus: &[u8]) -> Vec<u8> {
    let [base, exponent, modulus] =
        [base, exponent, modulus].map(|number| bignum::from_be_bytes::<64>(number).unwrap());
    let result = Modulus::new(&modulus).unwrap().pow(&base, &exponent);
    let mut bytes = vec![0; 0x100];
    bignum::to_be_bytes(&result, &mut bytes);
    bytes
}

struct Operation {
    key: u64,
    result: u32,
    output: Vec<u8>,
}

struct Mapping {
    device_address: usize,
    address: usize,
    size: usize,
    permission: MemoryPermission,
}

#[derive(Default)]
struct State {
    slots: [Block; PHYSICAL_SLOTS],
    config: HashMap<u32, [u64; 4]>,
    private_keys: HashMap<u32, Vec<u8>>,
    operation: Option<Operation>,
    operation_count: u64,
    mappings: Vec<Mapping>,
    calls: Vec<Function>,
    next_error: Option<(Function, u32)>,
    random: u8,
    firmware_updates: usize,
}

/// The console below the server.
#[derive(Default)]
pub struct Fake(Mutex<State>);

impl std::fmt::Debug for Fake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fake").finish_non_exhaustive()
    }
}

impl Fake {
    /// Returns the calls since the last time.
    pub fn take_calls(&self) -> Vec<Function> {
        std::mem::take(&mut self.0.lock().unwrap().calls)
    }

    pub fn set(&self, item: ConfigItem, value: [u64; 4]) {
        self.0.lock().unwrap().config.insert(item.0, value);
    }

    /// Lets the next call of a function fail.
    pub fn fail(&self, function: Function, error: u32) {
        self.0.lock().unwrap().next_error = Some((function, error));
    }

    /// Lets the next operation of the engine fail after its call.
    pub fn fail_operation(&self, error: u32) {
        self.fail(Function(0), error);
    }

    pub fn slot(&self, physical: usize) -> Block {
        self.0.lock().unwrap().slots[physical]
    }

    pub fn mapping_count(&self) -> usize {
        self.0.lock().unwrap().mappings.len()
    }

    pub fn has_operation(&self) -> bool {
        self.0.lock().unwrap().operation.is_some()
    }

    pub fn firmware_updates(&self) -> usize {
        self.0.lock().unwrap().firmware_updates
    }
}

/// Reads memory that an argument has the address of.
fn read(address: u64, size: u64) -> Result<Vec<u8>, u32> {
    check_buffer(address, size)?;
    let pointer = std::ptr::with_exposed_provenance::<u8>(address as usize);
    // SAFETY: The server passes the address and size of memory that it has borrowed.
    Ok(unsafe { std::slice::from_raw_parts(pointer, size as usize) }.to_vec())
}

fn write(address: u64, data: &[u8]) -> Result<(), u32> {
    check_buffer(address, data.len() as u64)?;
    let pointer = std::ptr::with_exposed_provenance_mut::<u8>(address as usize);
    // SAFETY: As in `read`.
    unsafe { pointer.copy_from_nonoverlapping(data.as_ptr(), data.len()) };
    Ok(())
}

/// The monitor maps a single page for each buffer.
fn check_buffer(address: u64, size: u64) -> Result<(), u32> {
    let is_in_page = address % 0x1000 + size <= 0x1000;
    if address != 0 && is_in_page {
        Ok(())
    } else {
        Err(2)
    }
}

impl State {
    /// Finds memory that the engine accesses, or panics as a real access would fail.
    fn device_memory(&self, address: u32, size: usize, permission: MemoryPermission) -> usize {
        let address = address as usize;
        let mapping = self.mappings.iter().find(|mapping| {
            let end = mapping.device_address + mapping.size;
            (mapping.device_address..end).contains(&address) && address + size <= end
        });
        let mapping = mapping.expect("the engine cannot reach the memory");
        assert!(mapping.permission.contains(permission));
        mapping.address + (address - mapping.device_address)
    }

    fn device_read(&self, address: u32, size: usize) -> Vec<u8> {
        let address = self.device_memory(address, size, MemoryPermission::READ);
        let pointer = std::ptr::with_exposed_provenance::<u8>(address);
        // SAFETY: The server has mapped the memory for the engine.
        unsafe { std::slice::from_raw_parts(pointer, size) }.to_vec()
    }

    fn device_write(&self, address: u32, data: &[u8]) {
        let address = self.device_memory(address, data.len(), MemoryPermission::WRITE);
        let pointer = std::ptr::with_exposed_provenance_mut::<u8>(address);
        // SAFETY: As above.
        unsafe { pointer.copy_from_nonoverlapping(data.as_ptr(), data.len()) };
    }

    /// Reads a list with one entry.
    fn device_list(&self, address: u32) -> (u32, usize) {
        let list = self.device_read(address, 12);
        let word = |index: usize| u32::from_le_bytes(list[index * 4..][..4].try_into().unwrap());
        assert_eq!(word(0), 0, "the list has more than one entry");
        (word(1), word(2) as usize)
    }

    fn slot(&mut self, index: u64) -> Result<&mut Block, u32> {
        self.slots.get_mut(index as usize).ok_or(2)
    }

    fn start(&mut self, output: Vec<u8>) -> Result<Registers, u32> {
        self.operation_count += 1;
        let result = self.next_error.take_if(|(function, _)| function.0 == 0);
        let key = 0xA5A5_0000 + self.operation_count;
        self.operation = Some(Operation {
            key,
            result: result.map_or(0, |(_, error)| error),
            output,
        });
        Ok([0, key, 0, 0, 0, 0, 0, 0])
    }

    fn finish(&mut self, key: u64) -> Result<Operation, u32> {
        match self.operation.take() {
            None => Err(4),
            Some(operation) if operation.key != key => {
                self.operation = Some(operation);
                Err(5)
            }
            Some(operation) => Ok(operation),
        }
    }

    fn call(&mut self, registers: Registers) -> Result<Registers, u32> {
        let [function, a, b, c, d, e, f, g] = registers;
        let function = Function(function as u32);
        self.calls.push(function);
        if let Some((_, error)) = self.next_error.take_if(|(failing, _)| *failing == function) {
            return Err(error);
        }
        let needs_engine = !matches!(
            function,
            Function::GET_RESULT
                | Function::GET_RESULT_DATA
                | Function::GET_CONFIG
                | Function::SET_CONFIG
        );
        if needs_engine && self.operation.is_some() {
            return Err(3);
        }

        let block = |low: u64, high: u64| bytemuck::cast::<_, Block>([low, high]);
        let reply = |block: Block| {
            let [low, high] = bytemuck::cast(block);
            Ok([0, low, high, 0, 0, 0, 0, 0])
        };
        match function {
            Function::GET_CONFIG => {
                let [a, b, c, d] = self.config.get(&(a as u32)).ok_or(2u32)?;
                Ok([0, *a, *b, *c, *d, 0, 0, 0])
            }
            Function::SET_CONFIG => {
                self.config.insert(a as u32, [c, d, e, f]);
                Ok([0; 8])
            }
            Function::GET_RESULT => {
                let operation = self.finish(a)?;
                Ok([0, operation.result.into(), 0, 0, 0, 0, 0, 0])
            }
            Function::GET_RESULT_DATA => {
                let operation = self.finish(a)?;
                if operation.result == 0 {
                    if operation.output.len() as u64 != c {
                        return Err(2);
                    }
                    write(b, &operation.output)?;
                }
                Ok([0, operation.result.into(), 0, 0, 0, 0, 0, 0])
            }
            Function::GENERATE_RANDOM_BYTES => {
                assert!(a <= 0x38);
                self.random += 1;
                Ok(bytemuck::cast([
                    [0; 8],
                    [self.random; 8],
                    [1; 8],
                    [2; 8],
                    [3; 8],
                    [4; 8],
                    [5; 8],
                    [6; 8],
                ]))
                .map(|mut registers: Registers| {
                    registers[0] = 0;
                    registers
                })
            }
            Function::GENERATE_AES_KEK => {
                reply(encrypt(SEAL, mix(block(a, b), c as u32, d as u32)))
            }
            Function::LOAD_AES_KEY => {
                *self.slot(a)? = final_key(block(b, c), block(d, e));
                Ok([0; 8])
            }
            Function::LOAD_PREPARED_AES_KEY => {
                *self.slot(a)? = decrypt(SEAL, block(b, c));
                Ok([0; 8])
            }
            Function::GENERATE_SPECIFIC_AES_KEY => {
                reply(encrypt(DEVICE_KEY, mix(block(a, b), c as u32, d as u32)))
            }
            Function::PREPARE_COMMON_ES_TITLE_KEY => {
                reply(encrypt(SEAL, mix(block(a, b), 0xE5, c as u32)))
            }
            Function::COMPUTE_AES => {
                let key = *self.slot(a & 7)?;
                let (input, input_size) = self.device_list(d as u32);
                let (output, output_size) = self.device_list(e as u32);
                assert!(input_size == f as usize && output_size >= input_size);
                let data = self.device_read(input, input_size);
                let iv = block(b, c);
                let data = if a >> 4 == CipherMode::Ctr as u64 {
                    ctr(key, iv, &data)
                } else {
                    assert_eq!(a >> 4, CipherMode::CbcDecrypt as u64);
                    let mut output = vec![0; data.len()];
                    CbcDecryptor::new(Aes128::new(&key), &iv).update(&mut output, &data);
                    output
                };
                self.device_write(output, &data);
                self.start(Vec::new())
            }
            Function::COMPUTE_CMAC => {
                let key = *self.slot(a)?;
                reply(CmacContext::mac(Aes128::new(&key), &read(b, c)?))
            }
            Function::MODULAR_EXPONENTIATE => {
                let result = power(&read(a, 0x100)?, &read(b, d)?, &read(c, 0x100)?);
                self.start(result)
            }
            Function::MODULAR_EXPONENTIATE_WITH_STORAGE_KEY => {
                let exponent = self.private_keys.get(&(c as u32)).ok_or(7u32)?;
                let result = power(&read(a, 0x100)?, exponent, &read(b, 0x100)?);
                self.start(result)
            }
            Function::PREPARE_ES_DEVICE_UNIQUE_KEY => {
                let exponent = self.private_keys.get(&ES_KEY).ok_or(7u32)?;
                let mut message = power(&read(a, 0x100)?, exponent, &read(b, 0x100)?);
                let label = bytemuck::cast([c, d, e, f]);
                let mut key = [0; 16];
                match oaep::unpad::<Sha256>(&mut key, &mut message, &label) {
                    Some(16) => self.start(encrypt(SEAL, mix(key, 0, g as u32)).to_vec()),
                    _ => {
                        self.start(Vec::new())?;
                        self.operation.as_mut().unwrap().result = 2;
                        Ok([0, self.operation.as_ref().unwrap().key, 0, 0, 0, 0, 0, 0])
                    }
                }
            }
            Function::DECRYPT_DEVICE_UNIQUE_DATA => {
                let key = final_key(block(a, b), block(f, g));
                let data = unwrap(key, &read(d, e)?)?;
                match DeviceUniqueDataMode(c as u32) {
                    DeviceUniqueDataMode::DECRYPT_DEVICE_UNIQUE_DATA => {
                        write(d, &data)?;
                        return Ok([0, data.len() as u64, 0, 0, 0, 0, 0, 0]);
                    }
                    DeviceUniqueDataMode::DECRYPT_AND_STORE_GC_KEY => {
                        self.private_keys.insert(StorageKeyMode::Gc as u32, data)
                    }
                    DeviceUniqueDataMode::DECRYPT_AND_STORE_ES_DEVICE_KEY => {
                        self.private_keys.insert(ES_KEY, data)
                    }
                    DeviceUniqueDataMode::DECRYPT_AND_STORE_SSL_KEY => {
                        self.private_keys.insert(StorageKeyMode::Ssl as u32, data)
                    }
                    DeviceUniqueDataMode::DECRYPT_AND_STORE_DRM_DEVICE_CERT_KEY => self
                        .private_keys
                        .insert(StorageKeyMode::DrmDeviceCert as u32, data),
                    _ => return Err(2),
                };
                Ok([0; 8])
            }
            Function::LOAD_ES_DEVICE_KEY | Function::DECRYPT_AND_STORE_GC_KEY => {
                let key = final_key(block(a, b), block(f, g));
                let data = unwrap(key, &read(d, e)?)?;
                let index = match function {
                    Function::LOAD_ES_DEVICE_KEY => ES_KEY,
                    _ => StorageKeyMode::Gc as u32,
                };
                self.private_keys.insert(index, data);
                Ok([0; 8])
            }
            Function::REENCRYPT_DEVICE_UNIQUE_DATA => {
                let keys = [a, f, b, g].map(|address| read(address, 16));
                let [access_dec, source_dec, access_enc, source_enc] =
                    keys.map(|key| Block::try_from(key.unwrap()).unwrap());
                let source = read(d, e)?;
                let data = unwrap(final_key(access_dec, source_dec), &source)?;
                let iv = *source.first_chunk().unwrap();
                write(d, &wrap(access_enc, source_enc, iv, &data))?;
                Ok([0; 8])
            }
            _ => panic!("unknown function {function:?}"),
        }
    }
}

const ES_KEY: u32 = 0x100;
pub const DEVICE_KEY: Block = *b"key of a console";

impl SecureMonitor for Fake {
    unsafe fn call(&self, registers: &mut Registers) {
        let function = Function(registers[0] as u32);
        let mut state = self.0.lock().unwrap();
        *registers = state
            .call(*registers)
            .unwrap_or_else(|error| [error.into(), 0, 0, 0, 0, 0, 0, 0]);
        let is_running = state.operation.is_some();
        drop(state);
        let ends = matches!(function, Function::GET_RESULT | Function::GET_RESULT_DATA);
        if is_running && !ends && registers[0] == 0 {
            simulation::raise_interrupt(INTERRUPT);
        }
    }
}

impl Platform for &'static Fake {
    type EngineMemory = &'static Fake;

    fn attach_engine(&self) -> &'static Fake {
        self
    }

    fn update_target_firmware(&self) {
        self.0.lock().unwrap().firmware_updates += 1;
    }
}

impl EngineMemory for &'static Fake {
    unsafe fn map(
        &self,
        address: usize,
        size: usize,
        device_address: u32,
        permission: MemoryPermission,
    ) {
        let device_address = device_address as usize;
        assert!(address.is_multiple_of(MEMORY_PAGE_SIZE) && size.is_multiple_of(MEMORY_PAGE_SIZE));
        assert_eq!(address % 0x40_0000, device_address % 0x40_0000);
        let mut state = self.0.lock().unwrap();
        let is_free = |mapping: &Mapping| {
            device_address + size <= mapping.device_address
                || mapping.device_address + mapping.size <= device_address
        };
        assert!(state.mappings.iter().all(is_free));
        state.mappings.push(Mapping {
            device_address,
            address,
            size,
            permission,
        });
    }

    unsafe fn unmap(&self, address: usize, size: usize, device_address: u32) {
        let mut state = self.0.lock().unwrap();
        assert!(state.operation.is_none(), "the engine still runs");
        let index = state.mappings.iter().position(|mapping| {
            let mapping = (mapping.device_address, mapping.address, mapping.size);
            mapping == (device_address as usize, address, size)
        });
        state.mappings.remove(index.expect("not mapped"));
    }
}

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

pub struct Fixture {
    pub fake: &'static Fake,
    pub manager: &'static SecureMonitorManager<&'static Fake>,
    pub pool: &'static ObjectPool<Service<&'static Fake>, { limits::OBJECTS }>,
    pub server: &'static ServerManager<7, { limits::SESSIONS }, { limits::POINTER_BUFFER }>,
}

impl Fixture {
    /// Opens a session for one client.
    pub fn open<K: Kind>(&self) -> Spl<K>
    where
        K::Interface: Implements,
    {
        Spl::from_session(self.session::<K::Interface>())
    }

    pub fn session<I: ?Sized + Implements>(&self) -> Session {
        let object = I::insert(self.pool, Service::new(self.manager)).expect("too many objects");
        Session::new(self.server.connect(object).unwrap()).unwrap()
    }
}

/// An interface of [`Service`].
pub trait Implements: Interface<Protocol = ams_sf::Cmif> {
    fn insert(
        pool: &'static ObjectPool<Service<&'static Fake>, { limits::OBJECTS }>,
        service: Service<&'static Fake>,
    ) -> Option<Object<Self>>;
}

macro_rules! implements {
    ($($interface:ident)*) => {$(
        impl Implements for dyn ams_spl::$interface {
            fn insert(
                pool: &'static ObjectPool<Service<&'static Fake>, { limits::OBJECTS }>,
                service: Service<&'static Fake>,
            ) -> Option<Object<Self>> {
                pool.insert(service)
            }
        }
    )*};
}

implements! {
    IRandomInterface IGeneralInterface ICryptoInterface ISslInterface IEsInterface IFsInterface
    IManuInterface IDeprecatedGeneralInterface
}

/// Runs a test against a server on a console with some version of the system.
pub fn with_server(firmware: TargetFirmware, test: impl FnOnce(&Fixture) + Send + 'static) {
    // The version is a global variable, so only one test can run at a time.
    static VERSION: Mutex<()> = Mutex::new(());
    let _guard = VERSION.lock().unwrap_or_else(PoisonError::into_inner);
    simulation::run(move || {
        set_target_firmware(firmware);
        let fake = shared(Fake::default());
        let interrupt = ConfigItem::SECURITY_ENGINE_INTERRUPT_NUMBER;
        fake.set(interrupt, [INTERRUPT as u64, 0, 0, 0]);
        let manager = shared(SecureMonitorManager::new(fake, KEY_SOURCES));
        manager.initialize();
        let fixture = Fixture {
            fake,
            manager,
            pool: shared(ObjectPool::new()),
            server: shared(ServerManager::new()),
        };
        fake.take_calls();

        let storage = shared(ThreadStorage::<0x8000>::new());
        let server = fixture.server;
        let thread = storage
            .spawn(&ThreadOptions::new("server", 16), || server.run())
            .unwrap();
        test(&fixture);
        server.request_stop();
        thread.join();
        assert!(!fake.has_operation(), "an operation was not finished");
        assert_eq!(fake.mapping_count(), 1, "only the work buffer stays mapped");
    });
}

pub fn monitor_error(code: u16) -> Error {
    spl::MODULE.error(code)
}

// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs programs on the cheat machine.

use ams_cheat::{Environment, Machine};
use ams_dmnt::{CheatDefinition, CheatEntry, CheatProcessMetadata, MemoryRegionExtents};
use ams_results::dmnt::cheat::VIRTUAL_MACHINE_INVALID_CONDITION_DEPTH;
use ams_results::{Result, svc};

const MAIN: u64 = 0x1000;
const HEAP: u64 = 0x2000;
const ALIAS: u64 = 0x3000;
const ASLR: u64 = 0x4000;
const MEMORY_SIZE: u64 = 0x6000;

/// Where [`registers`] puts the registers.
const REGISTERS: u32 = 0x5000;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Read(u64, u64),
    Write(u64, Vec<u8>),
    Pause,
    Resume,
    Log(u32, u64),
}

/// An application whose memory starts at address zero.
#[derive(Debug)]
struct World {
    memory: Vec<u8>,
    events: Vec<Event>,
}

impl World {
    fn new() -> Self {
        let words = (0..MEMORY_SIZE as u32 / 4).map(|index| index.wrapping_mul(0x9E37_79B9) >> 17);
        Self {
            memory: words.flat_map(u32::to_le_bytes).collect(),
            events: Vec::new(),
        }
    }

    fn bytes(&mut self, address: u64, size: usize) -> Result<&mut [u8]> {
        let end = address.checked_add(size as u64);
        let end = end.filter(|&end| end <= MEMORY_SIZE);
        let end = end.ok_or(svc::INVALID_ADDRESS)?;
        Ok(&mut self.memory[address as usize..end as usize])
    }

    fn word(&mut self, address: u64) -> u64 {
        let bytes = self.bytes(address, 8).unwrap();
        u64::from_le_bytes(bytes.try_into().unwrap())
    }

    fn set_word(&mut self, address: u64, value: u64) {
        let bytes = self.bytes(address, 8).unwrap();
        bytes.copy_from_slice(&value.to_le_bytes());
    }
}

impl Environment for World {
    fn read(&mut self, address: u64, buffer: &mut [u8]) -> Result {
        self.events.push(Event::Read(address, buffer.len() as u64));
        buffer.copy_from_slice(self.bytes(address, buffer.len())?);
        Ok(())
    }

    fn write(&mut self, address: u64, data: &[u8]) -> Result {
        self.events.push(Event::Write(address, data.to_vec()));
        self.bytes(address, data.len())?.copy_from_slice(data);
        Ok(())
    }

    fn pause(&mut self) {
        self.events.push(Event::Pause);
    }

    fn resume(&mut self) {
        self.events.push(Event::Resume);
    }

    fn log(&mut self, log_id: u32, value: u64) {
        self.events.push(Event::Log(log_id, value));
    }
}

fn metadata() -> CheatProcessMetadata {
    let region = |base| MemoryRegionExtents { base, size: 0x1000 };
    CheatProcessMetadata {
        main_nso_extents: region(MAIN),
        heap_extents: region(HEAP),
        alias_extents: region(ALIAS),
        aslr_extents: region(ASLR),
        ..CheatProcessMetadata::EMPTY
    }
}

fn cheat(opcodes: &[u32], is_enabled: bool) -> CheatEntry {
    CheatEntry {
        enabled: is_enabled.into(),
        definition: CheatDefinition::new(b"test", opcodes).unwrap(),
        ..CheatEntry::EMPTY
    }
}

fn load(opcodes: &[u32]) -> Machine {
    let mut machine = Machine::new();
    assert!(machine.load(&[cheat(opcodes, true)]));
    machine
}

/// Runs a program once and returns what it did.
fn events(opcodes: &[u32]) -> Vec<Event> {
    let mut world = World::new();
    load(opcodes).run(&metadata(), 0, &mut world).unwrap();
    world.events
}

/// Runs a program in a world and returns the registers afterwards.
fn registers_in(world: &mut World, opcodes: &[u32], keys: u64) -> [u64; 16] {
    let mut opcodes = opcodes.to_vec();
    for register in 0..16 {
        opcodes.extend([0xA800_0440 | register << 20, REGISTERS + 8 * register]);
    }
    load(&opcodes).run(&metadata(), keys, world).unwrap();
    core::array::from_fn(|register| world.word(u64::from(REGISTERS) + 8 * register as u64))
}

fn registers(opcodes: &[u32]) -> [u64; 16] {
    registers_in(&mut World::new(), opcodes, 0)
}

/// Returns whether a condition lets the program continue. It gets the start of the program.
fn is_met(world: &mut World, condition: &[u32], keys: u64) -> bool {
    // The register is 1 after the block, or 2 after its `else`.
    let block = [
        0x4000_0000,
        0,
        1,
        0x2100_0000,
        0x4000_0000,
        0,
        2,
        0x2000_0000,
    ];
    match registers_in(world, &[condition, &block].concat(), keys)[0] {
        1 => true,
        2 => false,
        other => panic!("both blocks or none ran: {other}"),
    }
}

/// Opcode 0.
#[test]
fn stores_values_relative_to_a_region() {
    let write = |address, bytes: &[u8]| [Event::Write(address, bytes.to_vec())];
    assert_eq!(
        events(&[0x0100_0000, 0x10, 0x1234_56AB]),
        write(MAIN + 0x10, &[0xAB])
    );
    assert_eq!(
        events(&[0x0210_0000, 0x10, 0x1234_56AB]),
        write(HEAP + 0x10, &[0xAB, 0x56])
    );
    let bytes = 0x1234_56AB_u32.to_le_bytes();
    assert_eq!(
        events(&[0x0420_0001, 0x10, 0x1234_56AB]),
        write(ALIAS + 0x1_0000_0010, &bytes)
    );
    let bytes = 0x1122_3344_5566_7788_u64.to_le_bytes();
    let program = [0x0830_0000, 0x10, 0x1122_3344, 0x5566_7788];
    assert_eq!(events(&program), write(ASLR + 0x10, &bytes));
    assert_eq!(events(&[0x0140_0000, 0x10, 7]), write(0x10, &[7]));
    // An unknown region is the main module.
    assert_eq!(events(&[0x01F0_0000, 0x10, 7]), write(MAIN + 0x10, &[7]));
    // Register 3 moves the address.
    let program = [0x4003_0000, 0, 0x20, 0x0103_0000, 0x10, 7];
    assert_eq!(events(&program), write(MAIN + 0x30, &[7]));
    // A width that does not exist writes nothing.
    assert_eq!(
        events(&[0x0300_0000, 0x10, 7, 0x0100_0000, 0, 1]),
        write(MAIN, &[1])
    );
}

/// Opcode 1.
#[test]
fn compares_memory() {
    let mut world = World::new();
    world.set_word(HEAP + 0x10, 0x100);
    let comparisons = [
        (1, [false, false, true]),
        (2, [false, true, true]),
        (3, [true, false, false]),
        (4, [true, true, false]),
        (5, [false, true, false]),
        (6, [true, false, true]),
        (7, [false, false, false]),
    ];
    for (comparison, expected) in comparisons {
        let results = [0x101, 0x100, 0xFF].map(|value| {
            let opcode = 0x1410_0000 | comparison << 16;
            is_met(&mut world, &[opcode, 0x10, value], 0)
        });
        assert_eq!(results, expected, "comparison {comparison}");
    }

    // Register 2 moves the address.
    let program = [0x4002_0000, 0, 8, 0x1415_1200, 8, 0x100];
    assert!(is_met(&mut world, &program, 0));
    // Memory that cannot be read counts as zero.
    assert!(is_met(&mut world, &[0x1445_0000, 0xFFFF_0000, 0], 0));
    // So does a width that does not exist, for both sides.
    assert!(is_met(&mut world, &[0x1315_0000, 0x10, 5], 0));
}

/// Opcode 2.
#[test]
fn nests_conditions() {
    const NEVER: [u32; 2] = [0x8000_0001, 0x4000_0000];
    let set = |register: u32| [0x4000_0000 | register << 16, 0, 1];
    let program = [
        &[NEVER[0]][..],
        &set(1),
        &[NEVER[0]],
        &set(2),
        &[0x2100_0000],
        &set(3),
        &[0x2000_0000, 0x2100_0000],
        &set(4),
        &[0x8000_0000],
        &set(5),
        &[0x2100_0000],
        &set(6),
        &[0x2000_0000, 0x2000_0000],
        &set(7),
        // An end without a start does nothing.
        &[0x2000_0000],
        &set(8),
    ];
    let registers = registers(&program.concat());
    assert_eq!(registers[1..9], [0, 0, 0, 1, 1, 0, 1, 1]);
}

#[test]
fn refuses_an_else_without_condition() {
    let result = load(&[0x2100_0000]).run(&metadata(), 0, &mut World::new());
    assert_eq!(result, Err(VIRTUAL_MACHINE_INVALID_CONDITION_DEPTH));
}

/// Opcode 3.
#[test]
fn repeats_loops() {
    let program = [
        0x3001_0000,
        3,
        0x3002_0000,
        2,
        0x7800_0000,
        1,
        0x3102_0000,
        0x3101_0000,
    ];
    assert_eq!(registers(&program)[..3], [6, 0, 0]);
}

/// Opcodes 4 and 5.
#[test]
fn loads_registers() {
    let mut world = World::new();
    for (base, value) in [(0, 0x11), (MAIN, 0x22), (HEAP, 0x33), (ALIAS, 0x44)] {
        world.set_word(base + 0x18, 0x8877_6655_4433_2200 | value);
    }
    let program = [
        &[0x4000_0000, 0x0123_4567, 0x89AB_CDEF][..],
        // From a region.
        &[0x5801_0000, 0x18],
        // Relative to the register itself.
        &[0x4002_0000, 0, 0x10],
        &[0x5802_1000, 8],
        // Relative to another register.
        &[0x4003_0000, 0, 0x2010],
        &[0x5804_2300, 8],
        // Relative to a region and another register.
        &[0x4005_0000, 0, 0x10],
        &[0x5826_3500, 8],
        // A smaller value only changes the low bytes.
        &[0x4007_0000, 0xFFFF_FFFF, 0xFFFF_FFFF],
        &[0x5217_0000, 0x18],
        // Neither memory that is not there nor a wrong width changes anything.
        &[0x4008_0000, 0, 5],
        &[0x5848_0000, 0xFFFF_0000],
        &[0x5318_0000, 0x18],
    ];
    let registers = registers_in(&mut world, &program.concat(), 0);
    assert_eq!(registers[0], 0x0123_4567_89AB_CDEF);
    assert_eq!(registers[1], 0x8877_6655_4433_2222);
    assert_eq!(registers[2], 0x8877_6655_4433_2211);
    assert_eq!(registers[4], 0x8877_6655_4433_2233);
    assert_eq!(registers[6], 0x8877_6655_4433_2244);
    assert_eq!(registers[7], 0xFFFF_FFFF_FFFF_2233);
    assert_eq!(registers[8], 5);
}

/// Opcode 6.
#[test]
fn stores_values_to_addresses() {
    let program = [
        &[0x4001_0000, 0, 0x100][..],
        &[0x4002_0000, 0, 0x20],
        &[0x6201_1000, 0, 0xABCD],
        &[0x6401_1120, 0, 0x1234_5678],
        // The address even moves for a width that does not exist.
        &[0x6301_1000, 0, 1],
    ];
    let mut world = World::new();
    let registers = registers_in(&mut world, &program.concat(), 0);
    assert_eq!(registers[1], 0x100 + 2 + 4 + 3);
    let expected = [
        Event::Write(0x100, vec![0xCD, 0xAB]),
        Event::Write(0x122, vec![0x78, 0x56, 0x34, 0x12]),
    ];
    assert_eq!(world.events[..2], expected);
}

/// Opcode 7.
#[test]
fn calculates_with_values() {
    let calculate = |width: u32, operation: u32, value| {
        let program = [
            0x4001_0000,
            0x8000_0000,
            0x0000_0110,
            0x7001_0000 | width << 24 | operation << 12,
            value,
        ];
        registers(&program)[1]
    };
    assert_eq!(calculate(8, 0, 0xFFFF_FFFF), 0x8000_0001_0000_010F);
    assert_eq!(calculate(8, 1, 0x111), 0x7FFF_FFFF_FFFF_FFFF);
    assert_eq!(calculate(8, 2, 2), 0x220);
    assert_eq!(calculate(8, 3, 4), 0x1100);
    assert_eq!(calculate(8, 4, 60), 8);
    assert_eq!(calculate(4, 1, 0x111), 0xFFFF_FFFF);
    assert_eq!(calculate(2, 0, 0x1_0001), 0x111);
    assert_eq!(calculate(1, 0, 1), 0x11);
    // Other operations only cut the value.
    assert_eq!(calculate(1, 5, 0), 0x10);
    assert_eq!(calculate(3, 0, 1), 0x8000_0000_0000_0111);
}

/// Opcodes 8 and C4.
#[test]
fn waits_for_keys() {
    let mut world = World::new();
    assert!(is_met(&mut world, &[0x8000_0003], 7));
    assert!(!is_met(&mut world, &[0x8000_0003], 5));
    let program = [0xC410_0000, 0x10, 1];
    assert!(is_met(&mut world, &program, 0x10_0000_0001));
    assert!(!is_met(&mut world, &program, 1));

    // Without repetition, the keys must be new.
    let mut machine = load(&[0xC400_0000, 0, 3, 0xFFF8_1400, 0x2000_0000]);
    let mut counts = Vec::new();
    for keys in [1, 3, 3, 7, 1, 3] {
        world.events.clear();
        machine.run(&metadata(), keys, &mut world).unwrap();
        counts.push(world.events.len());
    }
    assert_eq!(counts, [0, 1, 0, 0, 0, 1]);
}

/// Opcode 9.
#[test]
fn calculates_with_registers() {
    let calculate = |width: u32, operation: u32, first: u64, second: u64| {
        let program = [
            0x4001_0000,
            (first >> 32) as u32,
            first as u32,
            0x4002_0000,
            (second >> 32) as u32,
            second as u32,
            0x9000_1020 | width << 24 | operation << 20,
        ];
        registers(&program)[0]
    };
    assert_eq!(calculate(8, 0, u64::MAX, 2), 1);
    assert_eq!(calculate(4, 1, 0, 1), 0xFFFF_FFFF);
    assert_eq!(calculate(2, 2, 0x100, 0x101), 0x100);
    assert_eq!(calculate(8, 3, 1, 63), 1 << 63);
    assert_eq!(calculate(8, 3, 1, 65), 2);
    assert_eq!(calculate(8, 4, 1 << 63, 63), 1);
    assert_eq!(calculate(8, 5, 0b1100, 0b1010), 0b1000);
    assert_eq!(calculate(8, 6, 0b1100, 0b1010), 0b1110);
    assert_eq!(calculate(1, 7, 0b1100, 0), 0b1111_0011);
    assert_eq!(calculate(8, 8, 0b1100, 0b1010), 0b0110);
    assert_eq!(calculate(1, 9, 0x1234, 5), 0x34);
    assert_eq!(calculate(8, 14, 3, 3), 0);

    let floats: [(u32, f64); 4] = [(10, 7.75), (11, 7.25), (12, 1.875), (13, 30.0)];
    for (operation, expected) in floats {
        let single = |value: f32| u64::from(value.to_bits());
        let result = calculate(4, operation, single(7.5), single(0.25));
        assert_eq!(result, single(expected as f32));
        let result = calculate(8, operation, 7.5_f64.to_bits(), 0.25_f64.to_bits());
        assert_eq!(f64::from_bits(result), expected);
        assert_eq!(calculate(2, operation, 1, 1), 0);
    }

    // With a value instead of the second register.
    assert_eq!(registers(&[0x9803_4100, 1, 2])[3], 0x1_0000_0002);
    assert_eq!(registers(&[0x9103_4100, 0x1234])[3], 0x34);
}

/// Opcode A.
#[test]
fn stores_registers() {
    let store = |opcode: u32, offset: &[u32]| {
        let setup = [
            &[0x4001_0000, 0, 0xAABB][..],
            &[0x4002_0000, 0, 0x100],
            &[0x4003_0000, 0, 0x10],
            &[opcode],
            offset,
        ];
        let mut world = World::new();
        let registers = registers_in(&mut world, &setup.concat(), 0);
        let Event::Write(address, data) = &world.events[0] else {
            panic!("{:?}", world.events[0]);
        };
        assert_eq!(data, &[0xBB, 0xAA]);
        (*address, registers[2])
    };
    assert_eq!(store(0xA212_0000, &[]), (0x100, 0x100));
    assert_eq!(store(0xA212_1000, &[]), (0x100, 0x102));
    assert_eq!(store(0xA212_0130, &[]), (0x110, 0x100));
    assert_eq!(store(0xA212_0201, &[0x20]), (0x1_0000_0120, 0x100));
    assert_eq!(store(0xA212_0310, &[]), (HEAP + 0x100, 0x100));
    assert_eq!(store(0xA212_1420, &[0x20]), (ALIAS + 0x20, 0x102));
    assert_eq!(store(0xA212_0530, &[0x20]), (ASLR + 0x120, 0x100));
    // An unknown kind of offset is none.
    assert_eq!(store(0xA212_0610, &[]), (0x100, 0x100));
}

/// Opcode C0.
#[test]
fn compares_registers() {
    let mut world = World::new();
    world.set_word(HEAP + 0x20, 0x1234);
    world.set_word(0x120, 0x1234);
    let mut check = |opcode: u32, rest: &[u32]| {
        let setup = [
            &[0x4001_0000, 0, 0x7000_1234][..],
            &[0x4002_0000, 0, 0x100],
            &[0x4003_0000, 0, 0x20],
            &[0x4004_0000, 0, 0x1234],
            &[opcode],
            rest,
        ];
        is_met(&mut world, &setup.concat(), 0)
    };
    assert!(check(0xC025_1010, &[0x20]));
    assert!(check(0xC025_1113, &[]));
    assert!(check(0xC025_1220, &[0x20]));
    assert!(check(0xC025_1323, &[]));
    assert!(check(0xC025_1400, &[0x9_1234]));
    assert!(check(0xC085_1400, &[0, 0x7000_1234]));
    assert!(check(0xC025_1540, &[]));
    assert!(check(0xC041_1540, &[]));
    assert!(!check(0xC045_1540, &[]));
}

/// Opcodes C1, C2 and C3.
#[test]
fn saves_registers() {
    let set = [
        &[0x4001_0000, 0, 1][..],
        &[0x4002_0000, 0, 2],
        &[0x4003_0000, 0, 3],
    ];
    let set = set.concat();
    let after = |opcodes: &[u32]| registers(&[&set, opcodes].concat())[1..5].to_vec();
    // Save 1 as 4, and restore that to 2.
    assert_eq!(after(&[0xC104_0110, 0xC102_0400]), [1, 1, 3, 0]);
    assert_eq!(
        after(&[0xC104_0110, 0xC104_0020, 0xC102_0400]),
        [1, 0, 3, 0]
    );
    assert_eq!(after(&[0xC102_0030]), [1, 0, 3, 0]);
    // Save, clear and restore 1 and 3, but clear the saved 3 before.
    assert_eq!(after(&[0xC210_001E, 0xC230_001A]), [0, 2, 0, 0]);
    let program = [0xC210_001E, 0xC230_001A, 0xC220_0008, 0xC200_000A];
    assert_eq!(after(&program), [1, 2, 0, 0]);
}

#[test]
fn keeps_static_registers() {
    let mut world = World::new();
    // Read 0x12, write 0x81. Reading 0x80 is a write too.
    let mut machine = load(&[0xC300_0121, 0xC300_0811, 0xC300_0802]);
    machine.set_static_register(0x12, 0x1234);
    machine.set_static_register(0x80, 5);
    machine.run(&metadata(), 0, &mut world).unwrap();
    assert_eq!(machine.static_register(0x81), 0x1234);
    assert_eq!(machine.static_register(0x80), 0);
    machine.reset_static_registers();
    assert_eq!(machine.static_register(0x12), 0);
}

/// Opcodes FF0, FF1 and FFF.
#[test]
fn pauses_and_logs() {
    let program = [
        0xFF00_0000,
        0xFF10_0000,
        0x4001_0000,
        0,
        0x1234_5678,
        0xFFF2_5410,
        0xFFF1_6040,
        0x10,
    ];
    let mut world = World::new();
    world.set_word(0x10, 0xAABB);
    load(&program).run(&metadata(), 0, &mut world).unwrap();
    let expected = [
        Event::Pause,
        Event::Resume,
        Event::Log(5, 0x5678),
        Event::Read(0x10, 1),
        Event::Log(6, 0xBB),
    ];
    assert_eq!(world.events, expected);
}

#[test]
fn stops_at_unknown_and_incomplete_opcodes() {
    for opcode in [
        0xB000_0000,
        0xC500_0000,
        0xD000_0000,
        0xE000_0000,
        0xF000_0000,
        0xFF20_0000,
    ] {
        assert_eq!(events(&[0xFF00_0000, opcode, 0xFF10_0000]), [Event::Pause]);
        // Also if it is in a block that does not run.
        let program = [0x8000_0001, opcode, 0x2000_0000, 0xFF10_0000];
        assert_eq!(events(&program), []);
    }
    for incomplete in [
        &[0x0400_0000, 0][..],
        &[0x0800_0000, 0, 0],
        &[0x4000_0000, 0],
    ] {
        assert_eq!(events(incomplete), []);
    }
}

#[test]
fn joins_the_enabled_cheats() {
    let mut machine = Machine::new();
    let cheats = [
        cheat(&[0xFF00_0000], true),
        cheat(&[0xFF00_0000], false),
        // An instruction can even continue in the next cheat.
        cheat(&[0x0140_0000, 0x10], true),
        cheat(&[7], true),
    ];
    assert!(machine.load(&cheats));
    assert_eq!(machine.program_size(), 4);
    let mut world = World::new();
    machine.run(&metadata(), 0, &mut world).unwrap();
    assert_eq!(world.events, [Event::Pause, Event::Write(0x10, vec![7])]);

    let large = cheat(&[0; 0x100], true);
    assert!(machine.load(&[large; 4]));
    assert_eq!(machine.program_size(), 0x400);
    assert!(!machine.load(&[large, large, large, large, cheat(&[0], true)]));
    assert_eq!(machine.program_size(), 0);
}

fn hash(start: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(start, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3)
    })
}

fn hash_event(sum: u64, event: &Event) -> u64 {
    let (kind, first, second) = match event {
        Event::Read(address, size) => (
            0,
            address.to_le_bytes().to_vec(),
            size.to_le_bytes().to_vec(),
        ),
        Event::Write(address, data) => (1, address.to_le_bytes().to_vec(), data.clone()),
        Event::Pause => (2, vec![], vec![]),
        Event::Resume => (3, vec![], vec![]),
        Event::Log(id, value) => (4, id.to_le_bytes().to_vec(), value.to_le_bytes().to_vec()),
    };
    hash(hash(hash(sum, &[kind]), &first), &second)
}

/// Every line has a random program and, for three runs one after another, the held keys and a hash
/// of everything that upstream's machine did.
#[test]
fn runs_random_programs_like_upstream() {
    for (index, line) in include_str!("expected/programs.txt").lines().enumerate() {
        let numbers = line.split(' ');
        let numbers: Vec<_> = numbers
            .map(|number| u64::from_str_radix(number, 16).unwrap())
            .collect();
        let (runs, opcodes) = numbers.split_at(6);
        let opcodes: Vec<_> = opcodes.iter().map(|&opcode| opcode as u32).collect();

        let mut machine = load(&opcodes);
        for register in 0..0x100 {
            machine.set_static_register(register, register as u64 * 0x11);
        }
        let mut world = World::new();
        for (run, expected) in runs.as_chunks::<2>().0.iter().enumerate() {
            world.events.clear();
            let result = machine.run(&metadata(), expected[0], &mut world);
            let result = result.map_or_else(|error| error.raw(), |()| 0);
            let mut sum = hash(0xCBF2_9CE4_8422_2325, &result.to_le_bytes());
            sum = world.events.iter().fold(sum, hash_event);
            sum = hash(sum, &world.memory);
            for register in 0..0x100 {
                sum = hash(sum, &machine.static_register(register).to_le_bytes());
            }
            assert_eq!(sum, expected[1], "program {index}, run {run}");
        }
    }
}

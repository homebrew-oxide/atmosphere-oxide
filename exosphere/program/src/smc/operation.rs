// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Operations of the security engine that go on after their call returns.
//!
//! The normal world gets a random key for the operation, and an interrupt when
//! it is done. Then it asks for the result with the key.

use ams_exo_se::{RSA_SIZE, Sha256Hash};
use ams_util::KIB;

use super::aes::EsKeyType;
use super::{Arguments, CallError, ensure, result_code};
use crate::Monitor;
use crate::interrupt::SECURITY_ENGINE_USER_INTERRUPT;
use crate::key_storage::ImportRsaKey;
use crate::platform::Platform;

/// The most bytes that a result can have.
const MAX_RESULT_SIZE: usize = KIB;

/// What an operation gives to the normal world.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Output {
    /// The engine has written it to memory of the normal world.
    None,
    Number,
    EsKey {
        generation: usize,
        key_type: EsKeyType,
        label_digest: Sha256Hash,
    },
}

/// What the engine does at the moment.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Step {
    Aes,
    /// The last exponentiation of an operation.
    Exponentiation,
    /// The first half of the test of a key pair.
    TestPublicKey(ImportRsaKey),
    /// The second half of the test of a key pair.
    TestPrivateKey(ImportRsaKey),
}

#[derive(Debug)]
pub(crate) struct Operation {
    /// Zero if there is no operation.
    key: u64,
    pub output: Output,
    pub step: Step,
    result: Result<(), CallError>,
    /// The number that waits for the test of its key pair.
    pub message: [u8; RSA_SIZE],
}

impl Operation {
    pub const NONE: Self = Self {
        key: 0,
        output: Output::None,
        step: Step::Aes,
        result: Err(CallError::Busy),
        message: [0; RSA_SIZE],
    };
}

impl<P: Platform> Monitor<P> {
    /// Runs a call that starts an operation. The security engine stays locked
    /// until the normal world gets the result.
    #[doc(alias = "LockSecurityEngineAndInvokeAsync")]
    #[doc(alias = "BeginAsyncOperation")]
    #[doc(alias = "CancelAsyncOperation")]
    pub(super) fn start_operation(
        &mut self,
        arguments: &mut Arguments,
        start: fn(&mut Self, &Arguments) -> Result<(), CallError>,
    ) -> Result<(), CallError> {
        self.lock_engine()?;
        let result = self.start_with_key(arguments, start);
        if result.is_err() {
            self.is_engine_locked = false;
        }
        result
    }

    fn start_with_key(
        &mut self,
        arguments: &mut Arguments,
        start: fn(&mut Self, &Arguments) -> Result<(), CallError>,
    ) -> Result<(), CallError> {
        ensure(self.operation.key == 0, CallError::Busy)?;
        let mut key = [0; 8];
        self.devices.engine.random_bytes(&mut key);
        let key = u64::from_le_bytes(key);
        ensure(key != 0, CallError::Busy)?;

        self.operation.result = Err(CallError::Busy);
        start(self, arguments)?;
        self.operation.key = key;
        arguments.0[1] = key;
        Ok(())
    }

    /// Goes on with the operation when the engine has finished a step.
    #[doc(alias = "SecurityEngineDoneHandler")]
    #[doc(alias = "TestRsaKeyDoneHandler")]
    pub(crate) fn handle_engine_interrupt(&mut self) {
        if !self.devices.engine.handle_interrupt() {
            return;
        }
        match self.operation.step {
            Step::Aes => {
                self.devices.engine.validate_result();
                self.end_operation(Ok(()));
            }
            Step::Exponentiation => self.end_operation(Ok(())),
            Step::TestPublicKey(key) => self.test_private_key(key),
            Step::TestPrivateKey(key) => {
                let is_started = self.start_exponentiation_after_test(key);
                if is_started.is_err() {
                    self.end_operation(is_started);
                }
            }
        }
    }

    #[doc(alias = "EndAsyncOperation")]
    fn end_operation(&mut self, result: Result<(), CallError>) {
        self.operation.result = result;
        self.devices
            .interrupts
            .set_pending(SECURITY_ENGINE_USER_INTERRUPT);
    }

    #[inline(never)]
    pub(super) fn get_result(&mut self, arguments: &mut Arguments) -> Result<(), CallError> {
        self.check_operation_key(arguments.0[1])?;
        let result = self.finish_operation(&mut [0; RSA_SIZE], 0);
        arguments.0[1] = result_code(result.map(|_| ()));
        Ok(())
    }

    /// If the operation has no data, the memory of the normal world does not
    /// change.
    #[inline(never)]
    pub(super) fn get_result_data(&mut self, arguments: &mut Arguments) -> Result<(), CallError> {
        let [_, key, address, size, ..] = arguments.0;
        self.check_operation_key(key)?;
        ensure(size <= MAX_RESULT_SIZE as u64, CallError::InvalidArgument)?;

        let mut buffer = [0; RSA_SIZE];
        let result = self.finish_operation(&mut buffer, size as usize);
        arguments.0[1] = result_code(result.map(|_| ()));
        let page = self.user_page(address)?;
        ensure(page.contains(address, size), CallError::InvalidArgument)?;
        self.write_user(address, &buffer[..result.unwrap_or(0)])
    }

    fn check_operation_key(&self, key: u64) -> Result<(), CallError> {
        ensure(self.operation.key != 0, CallError::NoAsyncOperation)?;
        ensure(self.operation.key == key, CallError::InvalidAsyncOperation)
    }

    /// Stores the result of the operation, whose key is not valid after that,
    /// at the start of the buffer. Returns how much data it has.
    ///
    /// If the operation still runs or has failed, the engine stays locked
    /// until the next sleep.
    #[doc(alias = "GetComputeAesResult")]
    #[doc(alias = "GetModularExponentiateResult")]
    #[doc(alias = "GetPrepareEsDeviceUniqueKeyResult")]
    fn finish_operation(
        &mut self,
        buffer: &mut [u8; RSA_SIZE],
        expected_size: usize,
    ) -> Result<usize, CallError> {
        self.operation.key = 0;
        self.operation.result?;
        let size = match self.operation.output {
            Output::None => 0,
            Output::Number => RSA_SIZE,
            Output::EsKey { .. } => 16,
        };
        let is_valid = size == 0 || size == expected_size;
        ensure(is_valid, CallError::InvalidArgument)?;

        self.is_engine_locked = false;
        match self.operation.output {
            Output::None => {}
            Output::Number => self.devices.engine.rsa_result(buffer),
            Output::EsKey {
                generation,
                key_type,
                label_digest,
            } => {
                let key = self.unwrap_es_key(buffer, generation, key_type, &label_digest);
                ams_crypto::clear(buffer);
                buffer[..size].copy_from_slice(&key?);
            }
        }
        Ok(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smc::CallError;
    use crate::testing::Setup;

    #[test]
    fn results_need_the_key_of_the_operation() {
        let mut setup = Setup::erista();
        let monitor = &mut setup.monitor;
        let mut arguments = Arguments([0, 5, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            monitor.get_result(&mut arguments),
            Err(CallError::NoAsyncOperation)
        );
        monitor
            .start_operation(&mut arguments, |_, _| Ok(()))
            .unwrap();
        let key = arguments.0[1];
        assert_ne!(key, 0);

        arguments.0[1] = !key;
        assert_eq!(
            monitor.get_result(&mut arguments),
            Err(CallError::InvalidAsyncOperation)
        );
        assert_eq!(
            monitor.start_operation(&mut arguments, |_, _| panic!("engine is in use")),
            Err(CallError::Busy)
        );
    }

    #[test]
    fn early_requests_keep_the_engine_locked() {
        let mut setup = Setup::erista();
        let monitor = &mut setup.monitor;
        let mut arguments = Arguments::default();
        monitor
            .start_operation(&mut arguments, |_, _| Ok(()))
            .unwrap();
        monitor.get_result(&mut arguments).unwrap();
        assert_eq!(arguments.0[1], CallError::Busy as u64);
        assert!(monitor.is_engine_locked);
        assert_eq!(
            monitor.get_result(&mut arguments),
            Err(CallError::NoAsyncOperation)
        );
    }

    #[test]
    fn failed_starts_release_the_engine() {
        let mut setup = Setup::erista();
        let monitor = &mut setup.monitor;
        let mut arguments = Arguments::default();
        let result = monitor.start_operation(&mut arguments, |_, _| Err(CallError::NotSupported));
        assert_eq!(result, Err(CallError::NotSupported));
        assert!(!monitor.is_engine_locked);
        assert_eq!(monitor.operation.key, 0);
    }
}

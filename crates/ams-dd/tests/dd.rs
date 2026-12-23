// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::cell::RefCell;

use ams_common::TargetFirmware;
use ams_dd::{
    CpuCache, DataCache, IdentityMapping, IoMapping, IoRegion, PhysicalAddress, ProcessCalls,
    ProcessMapping, ProcessRegisters, RegionMapping, map_registers,
};
use ams_reg::{Registers, fields, registers};
use ams_results::{Result, svc};

registers! {
    /// Registers for the tests.
    pub block Device: 0x1000;
    VALUE = 0x400;
}
fields! {
    Device:
    VALUE_LOW = 0, 8;
}

#[test]
fn region_mapping() {
    let regions = [
        IoRegion {
            physical: 0x6000_6000,
            virtual_address: 0x1F00_0000,
            size: 0x1000,
        },
        IoRegion {
            physical: 0x7000_0000,
            virtual_address: 0x1F01_0000,
            size: 0x4000,
        },
    ];
    let mapping = RegionMapping(&regions);
    assert_eq!(mapping.query(0x6000_6010, 4), Some(0x1F00_0010));
    assert_eq!(mapping.query(0x7000_0000, 0x4000), Some(0x1F01_0000));
    // Not completely in a region.
    assert_eq!(mapping.query(0x7000_3FFC, 8), Some(0x7000_3FFC));
    assert_eq!(mapping.query(0x5000_0000, 4), Some(0x5000_0000));
    assert_eq!(IdentityMapping.query(0x1234, 4), Some(0x1234));
}

#[test]
fn mapped_registers() {
    let memory = vec![0u64; 0x200];
    let regions = [IoRegion {
        physical: 0x7000_0000,
        virtual_address: memory.as_ptr().expose_provenance(),
        size: 0x1000,
    }];
    // SAFETY: The memory is large enough, aligned and only accessed through the
    // result until it is dropped.
    let registers = unsafe { map_registers::<Device>(&RegionMapping(&regions), 0x7000_0000) };
    let registers = registers.unwrap();
    assert_eq!(registers.address(), memory.as_ptr().addr());
    assert_eq!(registers.read(VALUE), 0);
}

struct Calls {
    firmware: TargetFirmware,
    log: RefCell<Vec<(&'static str, u64, u64, u32)>>,
}

impl Calls {
    fn new(firmware: TargetFirmware) -> Self {
        Self {
            firmware,
            log: RefCell::default(),
        }
    }

    fn log(&self, name: &'static str, address: u64, size_or_mask: u64, value: u32) {
        self.log
            .borrow_mut()
            .push((name, address, size_or_mask, value));
    }
}

impl ProcessCalls for Calls {
    fn firmware(&self) -> TargetFirmware {
        self.firmware
    }

    fn query_memory_mapping(&self, address: PhysicalAddress, size: u64) -> Result<(u64, u64)> {
        self.log("query", address, size, 0);
        match address {
            0x7000_D000 => Ok((0x1000_0000, 0x1000)),
            0x7000_F000 => Err(svc::INVALID_ADDRESS),
            _ => Err(svc::NOT_FOUND),
        }
    }

    fn legacy_query_io_mapping(&self, address: PhysicalAddress, size: u64) -> Result<u64> {
        self.log("legacy", address, size, 0);
        Ok(0x2000_0000)
    }

    fn read_write_register(&self, address: PhysicalAddress, mask: u32, value: u32) -> Result<u32> {
        self.log("svc", address, mask.into(), value);
        Ok(0x1234)
    }

    fn read_write_secure_register(
        &self,
        address: PhysicalAddress,
        mask: u32,
        value: u32,
    ) -> Result<u32> {
        self.log("smc", address, mask.into(), value);
        Ok(0x5678)
    }
}

#[test]
fn process_mapping() {
    let calls = Calls::new(TargetFirmware::V10_0_0);
    let mapping = ProcessMapping(&calls);
    assert_eq!(mapping.query(0x7000_D404, 0x20), Some(0x1000_0404));
    assert_eq!(mapping.query(0x7000_E000, 0x20), None);
    assert_eq!(
        *calls.log.borrow(),
        [
            ("query", 0x7000_D000, 0x424, 0),
            ("query", 0x7000_E000, 0x20, 0)
        ]
    );

    let calls = Calls::new(TargetFirmware::V9_2_0);
    assert_eq!(
        ProcessMapping(&calls).query(0x7000_D404, 0x20),
        Some(0x2000_0404)
    );
    assert_eq!(*calls.log.borrow(), [("legacy", 0x7000_D000, 0x424, 0)]);
}

#[test]
#[should_panic(expected = "no mapping for 0x7000f000")]
fn process_mapping_failure() {
    ProcessMapping(Calls::new(TargetFirmware::V10_0_0)).query(0x7000_F000, 0x20);
}

#[test]
fn process_registers() {
    let calls = Calls::new(TargetFirmware::CURRENT);
    // SAFETY: The calls only log.
    let memory_controller = unsafe { ProcessRegisters::<Device, _>::new(&calls, 0x7001_9000) };
    // SAFETY: As above.
    let pmc = unsafe { ProcessRegisters::<Device, _>::new(&calls, 0x7000_E000) };

    assert_eq!(memory_controller.read(VALUE), 0x1234);
    assert_eq!(pmc.read(VALUE), 0x5678);
    pmc.write(VALUE, 7);
    pmc.modify(VALUE, VALUE_LOW.value(3));
    assert_eq!(
        *calls.log.borrow(),
        [
            ("svc", 0x7001_9400, 0, 0),
            ("smc", 0x7000_E400, 0, 0),
            ("smc", 0x7000_E400, 0xFFFF_FFFF, 7),
            ("smc", 0x7000_E400, 0xFF, 3),
        ]
    );
}

#[test]
fn cache_maintenance_keeps_data() {
    let mut buffer: Vec<u8> = (0..=255).cycle().take(1000).collect();
    let expected = buffer.clone();
    CpuCache.store(&buffer[1..]);
    CpuCache.flush(&buffer[..999]);
    CpuCache.invalidate(&mut buffer[3..500]);
    CpuCache.flush(&[]);
    assert_eq!(buffer, expected);
}

// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_fs::ContentAttributes;
use ams_ncm_types::{ContentMetaPlatform, ProgramId};
use ams_sf::values;
use bytemuck::{Pod, Zeroable};

bitflags::bitflags! {
    #[doc(alias = "ProgramInfoFlag")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct ProgramInfoFlags: u16 {
        #[doc(alias = "ProgramInfoFlag_SystemModule")]
        const SYSTEM_MODULE = 0;
        #[doc(alias = "ProgramInfoFlag_Application")]
        const APPLICATION = 1;
        #[doc(alias = "ProgramInfoFlag_Applet")]
        const APPLET = 2;
        #[doc(alias = "ProgramInfoFlag_InvalidType")]
        const INVALID_TYPE = 3;
        #[doc(alias = "ProgramInfoFlag_ApplicationTypeMask")]
        const APPLICATION_TYPE_MASK = 3;
        #[doc(alias = "ProgramInfoFlag_AllowDebug")]
        const ALLOW_DEBUG = 1 << 2;
        const _ = !0;
    }

    /// What the process manager asks for when it creates a process.
    #[doc(alias = "CreateProcessParameterFlag")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct CreateProcessFlags: u32 {
        #[doc(alias = "CreateProcessParameterFlag_EnableJitDebug")]
        const ENABLE_JIT_DEBUG = 1 << 0;
        #[doc(alias = "CreateProcessParameterFlag_DisableAslr")]
        const DISABLE_ASLR = 1 << 1;
        const _ = !0;
    }
}

impl ProgramInfoFlags {
    /// Returns only the bits that tell applications, applets and system modules apart.
    pub const fn application_type(self) -> Self {
        self.intersection(Self::APPLICATION_TYPE_MASK)
    }
}

/// What the process manager has to know about a program to start it.
///
/// The access control data are in [`Self::access_control`], one part after the other.
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ProgramInfo {
    pub main_thread_priority: u8,
    pub default_cpu_id: u8,
    pub flags: ProgramInfoFlags,
    pub main_thread_stack_size: u32,
    pub program_id: ProgramId,
    pub acid_sac_size: u32,
    pub aci_sac_size: u32,
    pub acid_fac_size: u32,
    pub aci_fah_size: u32,
    reserved: [u8; 0x10],
    #[doc(alias = "ac_buffer")]
    pub access_control: [u8; 0x3E0],
}

/// The parts of [`ProgramInfo::access_control`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessControl<'a> {
    /// The services that the owner of the key allows.
    pub acid_sac: &'a [u8],
    /// The services that the program asks for.
    pub aci_sac: &'a [u8],
    /// The parts of the file system that the owner of the key allows.
    pub acid_fac: &'a [u8],
    /// The parts of the file system that the program asks for.
    pub aci_fah: &'a [u8],
}

impl ProgramInfo {
    /// Takes the access control data apart. Returns `None` if they are larger than the buffer.
    pub fn split_access_control(&self) -> Option<AccessControl<'_>> {
        let (acid_sac, rest) = self
            .access_control
            .split_at_checked(self.acid_sac_size as usize)?;
        let (aci_sac, rest) = rest.split_at_checked(self.aci_sac_size as usize)?;
        let (acid_fac, rest) = rest.split_at_checked(self.acid_fac_size as usize)?;
        let aci_fah = rest.get(..self.aci_fah_size as usize)?;
        Some(AccessControl {
            acid_sac,
            aci_sac,
            acid_fac,
            aci_fah,
        })
    }
}

impl fmt::Debug for ProgramInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgramInfo")
            .field("program_id", &self.program_id)
            .field("flags", &self.flags)
            .finish_non_exhaustive()
    }
}

/// The header of the memory with the arguments of a program, which follow it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ProgramArguments {
    pub allocated_size: u32,
    pub arguments_size: u32,
    reserved: [u8; 0x18],
}

impl ProgramArguments {
    pub const fn new(allocated_size: u32, arguments_size: u32) -> Self {
        Self {
            allocated_size,
            arguments_size,
            reserved: [0; 0x18],
        }
    }
}

/// Names a program that the loader keeps in mind until it is unpinned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct PinId(pub u64);

/// One module of a process, which came from an NSO or an NRO.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ModuleInfo {
    pub module_id: [u8; 0x20],
    pub address: u64,
    pub size: u64,
}

/// What the content manager knows about a program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ProgramAttributes {
    pub platform: ContentMetaPlatform,
    pub content_attributes: ContentAttributes,
}

const _: () = {
    assert!(size_of::<ProgramInfo>() == 0x410);
    assert!(core::mem::offset_of!(ProgramInfo, access_control) == 0x30);
    assert!(size_of::<ProgramArguments>() == 0x20);
    assert!(size_of::<ModuleInfo>() == 0x30);
    assert!(size_of::<ProgramAttributes>() == 2);
};

values!(CreateProcessFlags, PinId, ProgramAttributes);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_access_control_data() {
        let mut info = ProgramInfo::zeroed();
        info.access_control = core::array::from_fn(|index| index as u8);
        (info.acid_sac_size, info.aci_sac_size) = (2, 1);
        (info.acid_fac_size, info.aci_fah_size) = (0, 3);
        let parts = info.split_access_control().unwrap();
        assert_eq!((parts.acid_sac, parts.aci_sac), (&[0, 1][..], &[2][..]));
        assert_eq!((parts.acid_fac, parts.aci_fah), (&[][..], &[3, 4, 5][..]));

        info.aci_fah_size = 0x3E0 - 3;
        assert!(info.split_access_control().is_some());
        info.aci_fah_size += 1;
        assert_eq!(info.split_access_control(), None);
        info.acid_sac_size = u32::MAX;
        assert_eq!(info.split_access_control(), None);
    }
}

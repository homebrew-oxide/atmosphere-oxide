// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::Result;

macro_rules! raw_enum {
    ($($(#[$meta:meta])* pub enum $name:ident { $($(#[$value_meta:meta])* $value:ident = $number:literal,)+ })+) => {
        $(
            $(#[$meta])*
            #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
            #[repr(u32)]
            pub enum $name {
                $($(#[$value_meta])* $value = $number,)+
            }

            impl $name {
                pub const fn from_raw(number: u32) -> Option<Self> {
                    match number {
                        $($number => Some(Self::$value),)+
                        _ => None,
                    }
                }
            }
        )+
    };
}

raw_enum! {
    pub enum Direction {
        Input = 0,
        Output = 1,
    }

    /// The level of a pad.
    #[doc(alias = "GpioValue")]
    pub enum Value {
        Low = 0,
        High = 1,
    }

    /// What triggers the interrupt of a pad.
    pub enum InterruptMode {
        LowLevel = 0,
        HighLevel = 1,
        RisingEdge = 2,
        FallingEdge = 3,
        AnyEdge = 4,
    }

    pub enum InterruptStatus {
        Inactive = 0,
        Active = 1,
    }

    pub enum WakePinDebugMode {
        AutoImmediateWake = 1,
        NoWake = 2,
    }
}

/// An open pad, no matter if it belongs to the driver in this process or to the service.
pub trait Pad {
    fn direction(&self) -> Result<Direction>;

    fn set_direction(&self, direction: Direction) -> Result;

    /// Returns the level that the pin has at the moment.
    fn value(&self) -> Result<Value>;

    /// Changes the level of an output.
    fn set_value(&self, value: Value) -> Result;
}

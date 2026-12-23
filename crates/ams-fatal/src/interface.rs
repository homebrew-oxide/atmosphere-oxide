// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ncm_types::{ProgramId, open_enums};
use ams_sf::{ClientProcessId, InStruct, MapAlias, OutCopyHandle, OutStruct, Result};
use ams_sf::{interface, values};
use bytemuck::{Pod, Zeroable};

use crate::CpuContext;

open_enums! {
    /// What the service does about an error.
    #[doc(alias = "FatalPolicy")]
    pub struct Policy(u32) {
        #[doc(alias = "FatalPolicy_ErrorReportAndErrorScreen")]
        ERROR_REPORT_AND_ERROR_SCREEN = 0,
        #[doc(alias = "FatalPolicy_ErrorReport")]
        ERROR_REPORT = 1,
        #[doc(alias = "FatalPolicy_ErrorScreen")]
        ERROR_SCREEN = 2,
    }
}

/// The hash of a stack trace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct HashedTraceContext {
    pub data: [u8; 0x20],
    pub data_count: u32,
}

const _: () = assert!(size_of::<HashedTraceContext>() == 0x24);
const _: () = assert!(align_of::<HashedTraceContext>() == 4);

values!(HashedTraceContext);

interface! {
    /// `fatal:u`
    ///
    /// The error is a value of its own here, and success is a valid one.
    pub trait IService(0x9132_8766) => ServiceClient {
        [0] fn throw_fatal(&self, error: Result, client: ClientProcessId) -> Result;
        [1] fn throw_fatal_with_policy(&self, error: Result, client: ClientProcessId, policy: Policy)
            -> Result;
        [2] fn throw_fatal_with_cpu_context(
            &self,
            error: Result,
            client: ClientProcessId,
            policy: Policy,
            context: InStruct<'_, CpuContext, MapAlias>,
        ) -> Result;
        /// Reports an error of another program.
        [3] fn throw_fatal_with_hashed_trace_context(
            &self,
            error: Result,
            client: ClientProcessId,
            program_id: ProgramId,
            context: HashedTraceContext,
        ) -> Result;
    }
}

interface! {
    /// `fatal:p`
    pub trait IPrivateService(0x6C3C_9791) => PrivateServiceClient {
        /// Returns an event that is signaled when there is an error. Only a few clients can get one.
        #[doc(alias = "GetFatalEvent")]
        [0] fn fatal_event(&self) -> Result<OutCopyHandle>;
        /// Returns the error, the program that reported it and what the service does about it.
        #[doc(alias = "GetFatalContext")]
        [10] fn fatal_context(&self, context: OutStruct<'_, CpuContext, MapAlias>)
            -> Result<(Result, ProgramId, Policy)>;
    }
}

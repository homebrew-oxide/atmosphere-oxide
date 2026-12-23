// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Registers of the security engine.
//!
//! Upstream's names have an `SE_` prefix.

use ams_reg::{fields, registers, values};
use ams_tegra::Switch;

registers! {
    /// One security engine.
    #[doc(alias = "SecurityEngineRegisters")]
    pub block SecurityEngineBlock: 0x2000;

    SE_SECURITY = 0x000;
    TZRAM_SECURITY = 0x004;
    OPERATION = 0x008;
    INT_ENABLE = 0x00C;
    INT_STATUS = 0x010;
    CONFIG = 0x014;
    IN_LL_ADDR = 0x018;
    IN_CUR_BYTE_ADDR = 0x01C;
    IN_CUR_LL_ID = 0x020;
    OUT_LL_ADDR = 0x024;
    OUT_CUR_BYTE_ADDR = 0x028;
    OUT_CUR_LL_ID = 0x02C;
    /// The first of 16 registers.
    HASH_RESULT = 0x030;
    CTX_SAVE_CONFIG = 0x070;
    CTX_SAVE_AUTO = 0x074;
    SHA_CONFIG = 0x200;
    /// The first of 4 registers.
    SHA_MSG_LENGTH = 0x204;
    /// The first of 4 registers.
    SHA_MSG_LEFT = 0x214;
    CRYPTO_SECURITY_PERKEY = 0x280;
    /// The first of 16 registers.
    CRYPTO_KEYTABLE_ACCESS = 0x284;
    CRYPTO_CONFIG = 0x304;
    /// The first of 4 registers.
    CRYPTO_LINEAR_CTR = 0x308;
    CRYPTO_LAST_BLOCK = 0x318;
    CRYPTO_KEYTABLE_ADDR = 0x31C;
    CRYPTO_KEYTABLE_DATA = 0x320;
    CRYPTO_KEYTABLE_DST = 0x330;
    RNG_CONFIG = 0x340;
    RNG_SRC_CONFIG = 0x344;
    RNG_RESEED_INTERVAL = 0x348;
    RSA_CONFIG = 0x400;
    RSA_KEY_SIZE = 0x404;
    RSA_EXP_SIZE = 0x408;
    RSA_SECURITY_PERKEY = 0x40C;
    /// The first of 2 registers.
    RSA_KEYTABLE_ACCESS = 0x410;
    RSA_KEYTABLE_ADDR = 0x420;
    RSA_KEYTABLE_DATA = 0x424;
    /// The first of 64 registers.
    RSA_OUTPUT = 0x428;
    TZRAM_OPERATION = 0x540;
    STATUS = 0x800;
    ERR_STATUS = 0x804;
    MISC = 0x808;
    SPARE = 0x80C;
    ENTROPY_DEBUG_COUNTER = 0x810;
}

fields! {
    SecurityEngineBlock:

    STATUS_STATE: State = 0;
    STATUS_MEM_INTERFACE: Busy = 2;

    SECURITY_HARD_SETTING: Protection = 0;
    SECURITY_ENG_DIS: Switch = 1;
    SECURITY_PERKEY_SETTING: Protection = 2;
    SECURITY_CTX_SAVE_TZ_LOCK: Protection = 4;
    SECURITY_CTX_TZ_LOCK_SOFT: Protection = 5;
    SECURITY_SOFT_SETTING: Protection = 16;

    TZRAM_OPERATION_REQ: bool = 0;
    TZRAM_OPERATION_MODE: TzramMode = 1;
    TZRAM_OPERATION_BUSY: bool = 2;
    TZRAM_OPERATION_CURR_ADDR = 16, 16;

    OPERATION_OP: Operation = 0;

    INT_ENABLE_IN_LL_BUF_RD: Switch = 0;
    INT_ENABLE_IN_DONE: Switch = 1;
    INT_ENABLE_OUT_LL_BUF_WR: Switch = 2;
    INT_ENABLE_OUT_DONE: Switch = 3;
    INT_ENABLE_SE_OP_DONE: Switch = 4;
    INT_ENABLE_RESEED_CNTR_EXHAUSTED: Switch = 5;
    INT_ENABLE_ERR_STAT: Switch = 16;

    // Writing a set bit back clears it.
    INT_STATUS_IN_LL_BUF_RD: bool = 0;
    INT_STATUS_IN_DONE: bool = 1;
    INT_STATUS_OUT_LL_BUF_WR: bool = 2;
    INT_STATUS_OUT_DONE: bool = 3;
    INT_STATUS_SE_OP_DONE: bool = 4;
    INT_STATUS_RESEED_CNTR_EXHAUSTED: bool = 5;
    INT_STATUS_ERR_STAT: bool = 16;

    CONFIG_DST: Destination = 2;
    CONFIG_DEC_ALG: DecryptAlgorithm = 8;
    CONFIG_ENC_ALG: EncryptAlgorithm = 12;
    /// The size of AES keys, see `MODE_KEY128` and the others.
    CONFIG_DEC_MODE = 16, 8;
    /// The size of AES keys or the hash algorithm.
    CONFIG_ENC_MODE = 24, 8;

    CTX_SAVE_CONFIG_AES_WORD_QUAD: WordQuad = 0;
    CTX_SAVE_CONFIG_PKA1_WORD_QUAD_L = 0, 4;
    CTX_SAVE_CONFIG_AES_KEY_INDEX = 8, 4;
    CTX_SAVE_CONFIG_RSA_WORD_QUAD = 12, 4;
    CTX_SAVE_CONFIG_PKA1_WORD_QUAD_H = 12, 4;
    /// The key slot times two, plus one for the modulus.
    CTX_SAVE_CONFIG_RSA_KEY_INDEX = 16, 2;
    CTX_SAVE_CONFIG_STICKY_WORD_QUAD = 24, 1;
    CTX_SAVE_CONFIG_SRC: ContextSource = 29;

    CTX_SAVE_AUTO_ENABLE: bool = 0;
    CTX_SAVE_AUTO_LOCK: bool = 8;
    CTX_SAVE_AUTO_CURR_CNT = 16, 10;

    SHA_CONFIG_HW_INIT_HASH = 0, 1;

    CRYPTO_KEYTABLE_ADDR_KEYIV_WORD = 0, 4;
    CRYPTO_KEYTABLE_ADDR_KEYIV_IV_WORD = 0, 2;
    CRYPTO_KEYTABLE_ADDR_KEYIV_KEY_WORD = 0, 3;
    CRYPTO_KEYTABLE_ADDR_KEYIV_IV_SEL: IvSelect = 2;
    CRYPTO_KEYTABLE_ADDR_KEYIV_KEYIV_SEL: KeyIvSelect = 3;
    CRYPTO_KEYTABLE_ADDR_KEYIV_KEY_SLOT = 4, 4;

    RSA_CONFIG_KEY_SLOT = 24, 1;

    RSA_KEYTABLE_ADDR_WORD_ADDR = 0, 6;
    RSA_KEYTABLE_ADDR_EXPMOD_SEL: RsaKeyPart = 6;
    RSA_KEYTABLE_ADDR_KEY_SLOT = 7, 1;
    RSA_KEYTABLE_ADDR_INPUT_MODE: RsaInputMode = 8;

    RSA_KEYTABLE_ACCESS_KEYREAD: Switch = 0;
    RSA_KEYTABLE_ACCESS_KEYUPDATE: Switch = 1;
    RSA_KEYTABLE_ACCESS_KEYUSE: Switch = 2;

    CRYPTO_CONFIG_HASH_ENB: Switch = 0;
    CRYPTO_CONFIG_XOR_POS: XorPosition = 1;
    CRYPTO_CONFIG_INPUT_SEL: InputSelect = 3;
    CRYPTO_CONFIG_VCTRAM_SEL: VectorSelect = 5;
    CRYPTO_CONFIG_IV_SELECT: IvSelect = 7;
    CRYPTO_CONFIG_CORE_SEL: Core = 8;
    CRYPTO_CONFIG_KEYSCH_BYPASS: Switch = 10;
    CRYPTO_CONFIG_CTR_CNTN = 11, 8;
    CRYPTO_CONFIG_KEY_INDEX = 24, 4;
    CRYPTO_CONFIG_MEMIF: MemoryInterface = 31;

    CRYPTO_KEYTABLE_DST_WORD_QUAD: WordQuad = 0;
    CRYPTO_KEYTABLE_DST_KEY_INDEX = 8, 4;

    RNG_CONFIG_MODE: RngMode = 0;
    RNG_CONFIG_SRC: RngSource = 2;

    RNG_SRC_CONFIG_RO_ENTROPY_SOURCE_LOCK: Switch = 0;
    RNG_SRC_CONFIG_RO_ENTROPY_SOURCE: Switch = 1;
    RNG_SRC_CONFIG_HW_DISABLE_CYA: Switch = 2;
    RNG_SRC_CONFIG_RO_ENTROPY_SUBSAMPLE = 4, 3;
    RNG_SRC_CONFIG_RO_ENTROPY_DATA_FLUSH = 8, 1;
}

values! {
    pub enum State { Idle, Busy, WaitOut, WaitIn }

    pub enum Busy { Idle, Busy }

    pub enum Protection { Secure, Nonsecure }

    pub enum TzramMode { Save, Restore }

    pub enum Operation {
        Abort, Start, RestartOut, CtxSave, RestartIn, Reserved5, Reserved6, Reserved7,
    }

    pub enum Destination {
        Memory, HashReg, KeyTable, Srk, RsaReg, Reserved5, Reserved6, Reserved7,
    }

    pub enum DecryptAlgorithm {
        Nop, AesDec, Reserved2, Reserved3, Reserved4, Reserved5, Reserved6, Reserved7, Reserved8,
        Reserved9, Reserved10, Reserved11, Reserved12, Reserved13, Reserved14, Reserved15,
    }

    pub enum EncryptAlgorithm {
        Nop, AesEnc, Rng, Sha, Rsa, Reserved5, Reserved6, Reserved7, Reserved8, Reserved9,
        Reserved10, Reserved11, Reserved12, Reserved13, Reserved14, Reserved15,
    }

    pub enum WordQuad { Keys0To3, Keys4To7, OriginalIv, UpdatedIv }

    pub enum ContextSource {
        StickyBits, RsaKeytable, AesKeytable, Pka1StickyBits, Mem, Reserved5, Srk, Pka1Keytable,
    }

    pub enum IvSelect { Original, Updated }

    pub enum KeyIvSelect { Key, Iv }

    pub enum RsaKeyPart { Exponent, Modulus }

    pub enum RsaInputMode { Register, Memory }

    pub enum XorPosition { Bypass, Reserved, Top, Bottom }

    pub enum InputSelect { Memory, Random, InitAesout, LinearCtr }

    pub enum VectorSelect { Memory, Reserved, InitAesout, InitPrevMemory }

    pub enum Core { Decrypt, Encrypt }

    pub enum MemoryInterface { Ahb, Mccif }

    pub enum RngMode { Normal, ForceInstantiation, ForceReseed, Reserved3 }

    pub enum RngSource { None, Entropy, Lfsr, Reserved3 }
}

#[doc(alias = "SE_CONFIG_ENC_MODE_AESMODE_KEY128")]
pub const MODE_KEY128: u32 = 0;
#[doc(alias = "SE_CONFIG_ENC_MODE_AESMODE_KEY192")]
pub const MODE_KEY192: u32 = 1;
#[doc(alias = "SE_CONFIG_ENC_MODE_AESMODE_KEY256")]
pub const MODE_KEY256: u32 = 2;
pub const MODE_SHA1: u32 = 1;
pub const MODE_SHA224: u32 = 4;
#[doc(alias = "SE_CONFIG_ENC_MODE_SHA256")]
pub const MODE_SHA256: u32 = 5;
pub const MODE_SHA384: u32 = 6;
pub const MODE_SHA512: u32 = 7;

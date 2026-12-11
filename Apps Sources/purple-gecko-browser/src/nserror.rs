/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */
//! `#![no_std]` adaptation of Gecko `xpcom/rust/nserror/src/lib.rs` (c2d0c09e).

#![allow(dead_code)]
#![allow(non_camel_case_types)]

#[repr(transparent)]
#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct nsresult(pub u32);

pub const NS_OK: nsresult = nsresult(0x0000_0000);
pub const NS_ERROR_FAILURE: nsresult = nsresult(0x8000_4005);
pub const NS_ERROR_INVALID_ARG: nsresult = nsresult(0x8007_0057);
pub const NS_ERROR_OUT_OF_MEMORY: nsresult = nsresult(0x8007_000E);
pub const NS_ERROR_NOT_AVAILABLE: nsresult = nsresult(0x8004_0111);
pub const NS_ERROR_UNKNOWN_HOST: nsresult = nsresult(0x804B_001E);
pub const NS_ERROR_CONNECTION_REFUSED: nsresult = nsresult(0x804B_000D);

impl nsresult {
    #[inline]
    pub const fn failed(self) -> bool {
        (self.0 >> 31) != 0
    }

    #[inline]
    pub const fn succeeded(self) -> bool {
        !self.failed()
    }

    #[inline]
    pub const fn to_result(self) -> Result<(), nsresult> {
        if self.failed() {
            Err(self)
        } else {
            Ok(())
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            NS_OK => "NS_OK",
            NS_ERROR_FAILURE => "NS_ERROR_FAILURE",
            NS_ERROR_INVALID_ARG => "NS_ERROR_INVALID_ARG",
            NS_ERROR_OUT_OF_MEMORY => "NS_ERROR_OUT_OF_MEMORY",
            NS_ERROR_NOT_AVAILABLE => "NS_ERROR_NOT_AVAILABLE",
            NS_ERROR_UNKNOWN_HOST => "NS_ERROR_UNKNOWN_HOST",
            NS_ERROR_CONNECTION_REFUSED => "NS_ERROR_CONNECTION_REFUSED",
            _ => "NS_ERROR_UNEXPECTED",
        }
    }
}

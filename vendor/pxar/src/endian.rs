//! Minimal endianness conversion trait, replacing the `endian_trait` crate.
//!
//! The `endian_trait` dependency has an unpatched vulnerability
//! (CVE-2021-29929 / GHSA-vpw8-43wm-rxw5), and pxar only ever needs
//! `to_le`/`from_le` conversions on its fixed-size on-disk format structs.
//! This in-crate trait provides exactly those two operations:
//!
//! * primitives delegate to the inherent `std` methods,
//! * the format structs implement it field-by-field in their defining
//!   modules (see `format` and `format::acl`), mirroring what the
//!   `endian_trait` derive macro used to generate.

pub(crate) trait Endian {
    /// Converts from host endian to little-endian order.
    fn to_le(self) -> Self;

    /// Converts from little-endian order to host endian.
    fn from_le(self) -> Self;
}

macro_rules! impl_endian_for_primitives {
    ($($t:ty),* $(,)?) => {
        $(
            impl Endian for $t {
                #[inline]
                fn to_le(self) -> Self {
                    <$t>::to_le(self)
                }

                #[inline]
                fn from_le(self) -> Self {
                    <$t>::from_le(self)
                }
            }
        )*
    };
}

// Only the integer widths used by the pxar on-disk format are implemented.
impl_endian_for_primitives!(u32, u64, i64);

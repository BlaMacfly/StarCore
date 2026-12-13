//! Values with a wire encoding, the building block of `#[derive(Field)]` and `#[derive(Message)]`
//! (`starcore-macros`).
//!
//! Integers are written with their own width unless a field says otherwise (`#[field(bits = N)]`), which is how
//! NexusForever's `writer.Write(value, bits)` packs most values.

use crate::bitstream::{BitReader, BitWriter, ReadError};

pub trait Field: Sized {
    /// Writes the value; `bits` is the width requested by the field, if any.
    fn write_field(&self, w: &mut BitWriter, bits: Option<u32>);
    fn read_field(r: &mut BitReader<'_>, bits: Option<u32>) -> Result<Self, ReadError>;
}

macro_rules! unsigned {
    ($($ty:ty),*) => {$(
        impl Field for $ty {
            fn write_field(&self, w: &mut BitWriter, bits: Option<u32>) {
                w.write_bits(u64::from(*self), bits.unwrap_or(<$ty>::BITS));
            }
            fn read_field(r: &mut BitReader<'_>, bits: Option<u32>) -> Result<Self, ReadError> {
                let bits = bits.unwrap_or(<$ty>::BITS);
                if bits > <$ty>::BITS {
                    return Err(ReadError::InvalidValue("field wider than its type"));
                }
                // Lossless: at most the type's width was read.
                Ok(r.read_bits(bits)? as $ty)
            }
        }
    )*};
}

unsigned!(u8, u16, u32, u64);

/// Signed values are written as their two's complement bits (NexusForever casts them to unsigned).
impl Field for i32 {
    fn write_field(&self, w: &mut BitWriter, bits: Option<u32>) {
        w.write_bits(u64::from(*self as u32), bits.unwrap_or(32));
    }
    fn read_field(r: &mut BitReader<'_>, bits: Option<u32>) -> Result<Self, ReadError> {
        Ok(u32::read_field(r, bits)? as i32)
    }
}

impl Field for bool {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bool(*self);
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        r.read_bool()
    }
}

impl Field for f32 {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_f32(*self);
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        r.read_f32()
    }
}

impl Field for f64 {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_f64(*self);
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        r.read_f64()
    }
}

/// A GUID: its 16 bytes.
impl Field for crate::Guid {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bytes(&self.0);
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let bytes = r.read_bytes(16)?;
        Ok(crate::Guid(bytes.try_into().map_err(|_| ReadError::UnexpectedEnd)?))
    }
}

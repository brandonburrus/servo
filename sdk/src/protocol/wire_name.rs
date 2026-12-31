//! The name that a value without fields has on the wire.

use serde::ser::{Error as _, Impossible, Serialize, Serializer};

/// The name that serde writes for `value`, a variant without fields. An `as_str` that asks
/// this cannot part ways with the log.
///
/// # Panics
///
/// For any other value, which the callers in this crate do not have.
pub(crate) fn wire_name<T: Serialize>(value: &T) -> &'static str {
    value
        .serialize(Name)
        .expect("a variant without fields is written as its name")
}

struct Name;

macro_rules! no_names {
    ($($method:ident($($arg:ident: $ty:ty),*) -> $ok:ty;)*) => {
        $(fn $method(self $(, $arg: $ty)*) -> Result<$ok, Self::Error> {
            $(let _ = $arg;)*
            Err(Self::Error::custom("this is no variant without fields"))
        })*
    };
}

type None = Impossible<&'static str, serde::de::value::Error>;

impl Serializer for Name {
    type Ok = &'static str;
    type Error = serde::de::value::Error;
    type SerializeSeq = None;
    type SerializeTuple = None;
    type SerializeTupleStruct = None;
    type SerializeTupleVariant = None;
    type SerializeMap = None;
    type SerializeStruct = None;
    type SerializeStructVariant = None;

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        Ok(variant)
    }

    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<Self::Ok, Self::Error> {
        self.serialize_none()
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<Self::Ok, Self::Error> {
        self.serialize_none()
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<Self::Ok, Self::Error> {
        self.serialize_none()
    }

    no_names! {
        serialize_bool(value: bool) -> Self::Ok;
        serialize_i8(value: i8) -> Self::Ok;
        serialize_i16(value: i16) -> Self::Ok;
        serialize_i32(value: i32) -> Self::Ok;
        serialize_i64(value: i64) -> Self::Ok;
        serialize_u8(value: u8) -> Self::Ok;
        serialize_u16(value: u16) -> Self::Ok;
        serialize_u32(value: u32) -> Self::Ok;
        serialize_u64(value: u64) -> Self::Ok;
        serialize_f32(value: f32) -> Self::Ok;
        serialize_f64(value: f64) -> Self::Ok;
        serialize_char(value: char) -> Self::Ok;
        serialize_str(value: &str) -> Self::Ok;
        serialize_bytes(value: &[u8]) -> Self::Ok;
        serialize_none() -> Self::Ok;
        serialize_unit() -> Self::Ok;
        serialize_unit_struct(name: &'static str) -> Self::Ok;
        serialize_seq(len: Option<usize>) -> None;
        serialize_tuple(len: usize) -> None;
        serialize_tuple_struct(name: &'static str, len: usize) -> None;
        serialize_tuple_variant(name: &'static str, index: u32, variant: &'static str, len: usize) -> None;
        serialize_map(len: Option<usize>) -> None;
        serialize_struct(name: &'static str, len: usize) -> None;
        serialize_struct_variant(name: &'static str, index: u32, variant: &'static str, len: usize) -> None;
    }
}

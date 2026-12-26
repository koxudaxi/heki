//! The library calls that build an instance of the class they are called on.

use serde::{Deserialize, Serialize};

/// Where a call building an instance of its receiver's class takes the fields' values from
/// (`EcosystemEntry::builds_receiver`): the keywords it is passed (`keywords`), the entries of the
/// mapping at position `arg` (the receiver not counted) or passed by the keyword `param`, or, with
/// no key, what it reads (`model_validate_json`). With `only_from_dict`, it builds one only when
/// that argument is a dict, which it hands to the code of the class that validates it: another
/// value it may return itself (`model_validate` of an instance).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FieldValues {
    pub keywords: bool,
    pub arg: Option<u8>,
    pub param: Option<String>,
    pub only_from_dict: bool,
    pub runs: ClassCode,
    /// The methods the call looks up on the class, itself and those it makes the instance by
    /// (`parse_obj` calls `cls.model_validate`): of a class that binds one of them itself, heki
    /// does not know whether the call builds one.
    pub through: Box<[String]>,
}

/// What a library call that builds an instance of a class runs of the class, its `__new__` aside.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassCode {
    /// Nothing: it stores the fields (`model_construct`, `model_copy`).
    #[default]
    New,
    /// The validators, of an object whose attributes it reads (`from_orm`).
    Validators,
    /// What a call of the class runs (`model_validate_json`).
    Call,
}

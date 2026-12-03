//! Library types: the declarations of library modules, as rows of the grammar
//! `scripts/build_typeshed_kb.py` defines ([`reader`]), and the layers of rows the receiver
//! typing reads them through ([`view`]): the embedded standard library, the bundled libraries,
//! and rows read at run time. Types and signatures only, never effects.

pub mod reader;
pub mod store;
pub mod view;

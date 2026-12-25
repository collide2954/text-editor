//! A client for the kernels of Jupyter, which run code and tell what it gives.

mod message;
mod output;
mod paper;
mod table;

pub use message::{Message, Signer};
pub use output::{Fault, Form, Output, Outputs, Picture, PictureKind, Plot, PlotKind, Shown};
pub use table::{Table, tables};

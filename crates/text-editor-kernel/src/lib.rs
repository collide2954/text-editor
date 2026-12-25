//! A client for the kernels of Jupyter, which run code and tell what it gives.

mod connection;
mod kernel;
mod message;
mod output;
mod paper;
mod process;
mod spec;
mod table;

pub use kernel::{End, Kernel, Stop, Told};
pub use message::{Message, Signer};
pub use output::{Fault, Form, Output, Outputs, Picture, PictureKind, Plot, PlotKind, Shown};
pub use spec::{Launch, find, places};
pub use table::{Table, tables};

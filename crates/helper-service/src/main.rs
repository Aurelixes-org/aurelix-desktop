#[cfg(any(target_os="linux",windows))]
mod install;
#[cfg(any(target_os="linux",windows,test))]
mod profile;
#[cfg(any(target_os="linux",windows))]
mod runtime;
#[cfg(target_os="linux")]
#[path="linux.rs"]
mod platform;
#[cfg(windows)]
#[path="windows.rs"]
mod platform;
#[cfg(any(target_os="linux",windows))]
fn main()->std::io::Result<()>{platform::main()}
#[cfg(not(any(target_os="linux",windows)))]
fn main(){std::process::exit(1)}

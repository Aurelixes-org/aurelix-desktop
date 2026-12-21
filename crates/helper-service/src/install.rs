use std::{fs::{self,File},io::{self,Read,Write},path::Path};
use tempfile::NamedTempFile;
use sha2::{Digest,Sha256};

/// Copy and verify the very bytes that will become the privileged executable.
/// The archive hashes in fetch-mihomo.sh pin the corresponding upstream downloads.
pub fn install_kernel(src:&Path,dest:&Path)->io::Result<()>{
    let expected=match (std::env::consts::OS,std::env::consts::ARCH){
        ("linux","aarch64")=>"482a2c247334e892356598d956d492067d100cc7cc874145b0e0c96e4529db13",
        ("linux","x86_64")=>"ca4825ba317d5c3bdc0822e64216c0f103fa58e4d80e1b2ee38f4e6f073526d4",
        ("windows","x86_64")=>"c9fd94ddd922bbf0151d046f3b3db4f4be02da9f8bfc32cf288acde0cd507f27",
        ("windows","aarch64")=>"3e673a3fe151bc27648a04a48067512fc51cf2995703869d4d0ce4045b9a4d16",
        _=>return Err(io::ErrorKind::Unsupported.into()),
    };
    let mut file=File::open(src)?;
    if !file.metadata()?.is_file() || file.metadata()?.len()>128*1024*1024{return Err(io::ErrorKind::InvalidData.into())}
    let mut bytes=Vec::new();(&mut file).take(128*1024*1024+1).read_to_end(&mut bytes)?;
    if format!("{:x}",Sha256::digest(&bytes))!=expected{return Err(io::ErrorKind::InvalidData.into())}
    install_file(&bytes[..],dest)
}
pub fn install_file(mut source:impl Read,dest:&Path)->io::Result<()>{
    let mut tmp=NamedTempFile::new_in(dest.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    io::copy(&mut source,&mut tmp)?;tmp.flush()?;
    #[cfg(unix)]
    {use std::os::unix::fs::PermissionsExt;tmp.as_file().set_permissions(fs::Permissions::from_mode(0o755))?;}
    tmp.as_file().sync_all()?;tmp.persist(dest)?;Ok(())
}
pub fn remove(file:&Path)->io::Result<()>{
    match fs::remove_file(file){Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(()),v=>v}
}

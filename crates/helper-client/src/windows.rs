use super::*;
use std::{ffi::OsStr, mem::{size_of,zeroed}, os::windows::{ffi::OsStrExt,io::{AsRawHandle,FromRawHandle,OwnedHandle,IntoRawHandle}},ptr::{null,null_mut}};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, LocalFree},
    Security::{Authorization::ConvertSidToStringSidW, GetTokenInformation,TokenUser,TOKEN_QUERY,TOKEN_USER},
    Storage::FileSystem::{CreateFileW,FILE_FLAG_OVERLAPPED,FILE_READ_DATA,FILE_WRITE_DATA,OPEN_EXISTING,SECURITY_IDENTIFICATION,SECURITY_SQOS_PRESENT},
    System::{Pipes::GetNamedPipeServerProcessId,Services::*,Threading::{GetCurrentProcess,OpenProcessToken,WaitForSingleObject,INFINITE,GetExitCodeProcess}},
    UI::{Shell::{ShellExecuteExW,SHELLEXECUTEINFOW,SEE_MASK_NOCLOSEPROCESS},WindowsAndMessaging::SW_HIDE}
};
fn wide(s:impl AsRef<OsStr>)->Vec<u16>{s.as_ref().encode_wide().chain([0]).collect()}
struct ServiceHandle(SC_HANDLE);
impl Drop for ServiceHandle {fn drop(&mut self){unsafe{CloseServiceHandle(self.0);}}}
fn service_pid()->io::Result<u32>{
    unsafe{
        let scm=OpenSCManagerW(null(),null(),SC_MANAGER_CONNECT);
        if scm.is_null(){return Err(io::Error::last_os_error())}
        let scm=ServiceHandle(scm);
        let service=OpenServiceW(scm.0,wide(SERVICE_NAME).as_ptr(),SERVICE_QUERY_STATUS);
        if service.is_null(){return Err(io::Error::last_os_error())}
        let service=ServiceHandle(service);
        let mut state:SERVICE_STATUS_PROCESS=zeroed();
        let mut count=0;
        if QueryServiceStatusEx(service.0,SC_STATUS_PROCESS_INFO,(&mut state as *mut SERVICE_STATUS_PROCESS).cast(),size_of::<SERVICE_STATUS_PROCESS>() as u32,&mut count)==0{return Err(io::Error::last_os_error())}
        if state.dwCurrentState!=SERVICE_RUNNING || state.dwProcessId==0{return Err(io::ErrorKind::NotConnected.into())}
        Ok(state.dwProcessId)
    }
}
const ERROR_PIPE_BUSY: i32 = 231;
const CONNECT_RETRY_ATTEMPTS: usize = 20;
const CONNECT_RETRY_DELAY: Duration = Duration::from_millis(100);

pub(crate) fn connect()->io::Result<tokio::net::windows::named_pipe::NamedPipeClient>{
    let pipe = wide(PIPE);
    unsafe{
        let mut last_err = None;
        let mut file = INVALID_HANDLE_VALUE;
        for attempt in 0..CONNECT_RETRY_ATTEMPTS {
            // Exclude FILE_CREATE_PIPE_INSTANCE. Generic write implicitly requests that privilege.
            file=CreateFileW(pipe.as_ptr(),FILE_READ_DATA|FILE_WRITE_DATA,0,null(),OPEN_EXISTING,FILE_FLAG_OVERLAPPED|SECURITY_SQOS_PRESENT|SECURITY_IDENTIFICATION,null_mut());
            if file!=INVALID_HANDLE_VALUE{break}
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempt + 1 < CONNECT_RETRY_ATTEMPTS {
                std::thread::sleep(CONNECT_RETRY_DELAY);
                last_err = Some(err);
                continue;
            }
            return Err(err);
        }
        if file==INVALID_HANDLE_VALUE{return Err(last_err.unwrap_or_else(io::Error::last_os_error))}
        let handle=OwnedHandle::from_raw_handle(file);
        let mut pid=0;
        if GetNamedPipeServerProcessId(handle.as_raw_handle(),&mut pid)==0{return Err(io::Error::last_os_error())}
        if pid!=service_pid()?{return Err(io::ErrorKind::PermissionDenied.into())}
        tokio::net::windows::named_pipe::NamedPipeClient::from_raw_handle(handle.into_raw_handle())
    }
}
fn current_sid()->io::Result<String>{
    unsafe{
        let mut raw=null_mut();
        if OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&mut raw)==0{return Err(io::Error::last_os_error())}
        let token=OwnedHandle::from_raw_handle(raw);
        let mut size=0;GetTokenInformation(token.as_raw_handle(),TokenUser,null_mut(),0,&mut size);
        if size==0{return Err(io::Error::last_os_error())}
        let mut storage=vec![0usize;(size as usize).div_ceil(size_of::<usize>())];
        if GetTokenInformation(token.as_raw_handle(),TokenUser,storage.as_mut_ptr().cast(),size,&mut size)==0{return Err(io::Error::last_os_error())}
        let user=&*storage.as_ptr().cast::<TOKEN_USER>();
        let mut sid=null_mut();
        if ConvertSidToStringSidW(user.User.Sid,&mut sid)==0{return Err(io::Error::last_os_error())}
        let mut n=0;while *sid.add(n)!=0{n+=1}
        let text=String::from_utf16_lossy(std::slice::from_raw_parts(sid,n));
        LocalFree(sid.cast());Ok(text)
    }
}
pub(crate) fn elevate(helper:&std::path::Path,action:&str,geodata_dir:Option<&std::path::Path>)->io::Result<()>{
    let binary=wide(helper);
    let params=match geodata_dir{
        Some(dir) if action=="install"=>format!("{action} {} \"{}\"",current_sid()?,dir.display()),
        _=>format!("{action} {}",current_sid()?),
    };
    let args=wide(params);let verb=wide("runas");
    unsafe{
        let mut execute:SHELLEXECUTEINFOW=zeroed();execute.cbSize=size_of::<SHELLEXECUTEINFOW>() as _;execute.fMask=SEE_MASK_NOCLOSEPROCESS;
        execute.lpFile=binary.as_ptr();execute.lpParameters=args.as_ptr();execute.lpVerb=verb.as_ptr();execute.nShow=SW_HIDE;
        if ShellExecuteExW(&mut execute)==0{return Err(io::Error::last_os_error())}
        let child=OwnedHandle::from_raw_handle(execute.hProcess);
        WaitForSingleObject(child.as_raw_handle(),INFINITE);
        let mut code=0;if GetExitCodeProcess(child.as_raw_handle(),&mut code)==0{return Err(io::Error::last_os_error())}
        if code!=0{return Err(io::Error::from_raw_os_error(code as _))}Ok(())
    }
}

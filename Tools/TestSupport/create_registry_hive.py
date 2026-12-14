"""Create a process-private registry fixture hive using the Windows offline registry API."""
import ctypes as c
from ctypes import wintypes as w
from pathlib import Path
import sys
p=Path(sys.argv[1]).resolve();root=Path(__file__).resolve().parents[2] / 'artifacts'
if not p.is_relative_to(root): raise ValueError('Hive must stay inside task artifacts')
if p.exists(): raise FileExistsError(p)
lib=c.WinDLL('offreg.dll');adv=c.WinDLL('advapi32.dll',use_last_error=True);kernel=c.WinDLL('kernel32.dll')
lib.ORCreateHive.argtypes=[c.POINTER(w.HANDLE)];lib.ORCreateHive.restype=w.DWORD
lib.ORSetKeySecurity.argtypes=[w.HANDLE,w.DWORD,w.LPVOID];lib.ORSetKeySecurity.restype=w.DWORD
lib.ORSaveHive.argtypes=[w.HANDLE,w.LPCWSTR,w.DWORD,w.DWORD];lib.ORSaveHive.restype=w.DWORD
lib.ORCloseHive.argtypes=[w.HANDLE];lib.ORCloseHive.restype=w.DWORD
adv.ConvertStringSecurityDescriptorToSecurityDescriptorW.argtypes=[w.LPCWSTR,w.DWORD,c.POINTER(w.LPVOID),c.POINTER(w.DWORD)];adv.ConvertStringSecurityDescriptorToSecurityDescriptorW.restype=w.BOOL
adv.OpenProcessToken.argtypes=[w.HANDLE,w.DWORD,c.POINTER(w.HANDLE)];adv.OpenProcessToken.restype=w.BOOL
adv.GetTokenInformation.argtypes=[w.HANDLE,w.DWORD,w.LPVOID,w.DWORD,c.POINTER(w.DWORD)];adv.GetTokenInformation.restype=w.BOOL
adv.ConvertSidToStringSidW.argtypes=[w.LPVOID,c.POINTER(w.LPWSTR)];adv.ConvertSidToStringSidW.restype=w.BOOL
kernel.GetCurrentProcess.argtypes=[];kernel.GetCurrentProcess.restype=w.HANDLE
kernel.CloseHandle.argtypes=[w.HANDLE];kernel.CloseHandle.restype=w.BOOL
kernel.LocalFree.argtypes=[w.LPVOID];kernel.LocalFree.restype=w.LPVOID
def current_user_sid():
 tok=w.HANDLE()
 if not adv.OpenProcessToken(kernel.GetCurrentProcess(),0x0008,c.byref(tok)): raise c.WinError(c.get_last_error())
 try:
  size=w.DWORD()
  adv.GetTokenInformation(tok,1,None,0,c.byref(size))
  if size.value==0: raise c.WinError(c.get_last_error())
  buf=c.create_string_buffer(size.value)
  if not adv.GetTokenInformation(tok,1,buf,size.value,c.byref(size)): raise c.WinError(c.get_last_error())
  sid_ptr=c.cast(buf,c.POINTER(w.LPVOID)).contents
  sid_str=w.LPWSTR()
  if not adv.ConvertSidToStringSidW(sid_ptr,c.byref(sid_str)): raise c.WinError(c.get_last_error())
  try: return sid_str.value
  finally: kernel.LocalFree(sid_str)
 finally: kernel.CloseHandle(tok)
h=w.HANDLE();sd=w.LPVOID()
def check(code):
 if code: raise OSError(code,'Offline registry operation failed')
sddl=f'D:P(A;;KA;;;SY)(A;;KA;;;BA)(A;;KA;;;{current_user_sid()})'
check(lib.ORCreateHive(c.byref(h)))
try:
 if not adv.ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl,1,c.byref(sd),None): raise c.WinError(c.get_last_error())
 try: check(lib.ORSetKeySecurity(h,4,sd))
 finally: kernel.LocalFree(sd)
 check(lib.ORSaveHive(h,str(p),6,1))
finally: check(lib.ORCloseHive(h))
print(p)

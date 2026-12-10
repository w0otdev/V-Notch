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
kernel.LocalFree.argtypes=[w.LPVOID];kernel.LocalFree.restype=w.LPVOID
h=w.HANDLE();sd=w.LPVOID()
def check(code):
 if code: raise OSError(code,'Offline registry operation failed')
check(lib.ORCreateHive(c.byref(h)))
try:
 if not adv.ConvertStringSecurityDescriptorToSecurityDescriptorW('D:P(A;;KA;;;WD)',1,c.byref(sd),None): raise c.WinError(c.get_last_error())
 try: check(lib.ORSetKeySecurity(h,4,sd))
 finally: kernel.LocalFree(sd)
 check(lib.ORSaveHive(h,str(p),6,1))
finally: check(lib.ORCloseHive(h))
print(p)

//! Direct Win32 calls for DPAPI, private DACLs, exclusive locks and CSPRNG.
//! No PowerShell or child process is involved.
use crate::error::{Error, Result};
use std::path::Path;

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicU64, Ordering};

    const ENTROPY: &[u8] = b"ChatGPTnx credentials v1";
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::{
            Authorization::*,
            Cryptography::{
                BCryptGenRandom, CryptProtectData, CryptUnprotectData,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG, CRYPTPROTECT_UI_FORBIDDEN,
                CRYPT_INTEGER_BLOB as DataBlob,
            },
            *,
        },
        Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION as ByHandleFileInformation,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, READ_CONTROL, WRITE_DAC,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    fn blob(data: &[u8]) -> Result<DataBlob> {
        let size = u32::try_from(data.len())
            .map_err(|_| Error::credential("Credential data is too large"))?;
        Ok(DataBlob {
            cbData: size,
            pbData: data.as_ptr().cast_mut(),
        })
    }

    fn dpapi(data: &[u8], decrypt: bool) -> Result<Vec<u8>> {
        let source = blob(data)?;
        let entropy = blob(ENTROPY)?;
        let mut output = DataBlob::default();
        // SAFETY: source and entropy point to live slices for the call; output
        // is a stack DataBlob initialized by CryptProtectData/CryptUnprotectData.
        let ok = unsafe {
            if decrypt {
                CryptUnprotectData(
                    &source,
                    null_mut(),
                    &entropy,
                    null_mut(),
                    null_mut(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptProtectData(
                    &source,
                    null(),
                    &entropy,
                    null_mut(),
                    null_mut(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            }
        };
        if ok == 0 {
            return Err(Error::credential(if decrypt {
                "Cannot decrypt credential for this Windows user"
            } else {
                "Cannot encrypt credential for this Windows user"
            }));
        }
        // SAFETY: DPAPI returned `size` bytes at `data` allocated with LocalAlloc.
        let bytes = unsafe {
            let result = if output.pbData.is_null() || output.cbData == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
            };
            LocalFree(output.pbData.cast());
            result
        };
        Ok(bytes)
    }

    pub fn dpapi_protect(data: &[u8]) -> Result<Vec<u8>> {
        dpapi(data, false)
    }

    pub fn dpapi_unprotect(data: &[u8]) -> Result<Vec<u8>> {
        dpapi(data, true)
    }

    struct TokenHandle(*mut c_void);
    impl Drop for TokenHandle {
        fn drop(&mut self) {
            // SAFETY: this guard owns the handle opened by OpenProcessToken.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn current_sid() -> Result<String> {
        let mut token = null_mut();
        // SAFETY: GetCurrentProcess returns a pseudo-handle; token is local storage.
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if opened == 0 || token.is_null() {
            return Err(Error::credential("Cannot identify current Windows user"));
        }
        let guard = TokenHandle(token);
        let mut needed = 0u32;
        // SAFETY: null probe with zero length is the documented sizing call.
        unsafe {
            GetTokenInformation(guard.0, 1, null_mut(), 0, &mut needed);
        }
        if needed == 0 {
            return Err(Error::credential("Cannot identify current Windows user"));
        }
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
        // SAFETY: buffer is aligned and sized to `needed`; the API writes one token user.
        let ok = unsafe {
            GetTokenInformation(guard.0, 1, buffer.as_mut_ptr().cast(), needed, &mut needed)
        };
        if ok == 0 {
            return Err(Error::credential("Cannot identify current Windows user"));
        }
        // SAFETY: TOKEN_USER begins with one PSID pointer written by the API.
        let sid = unsafe { *(buffer.as_ptr().cast::<*mut c_void>()) };
        let mut text = null_mut();
        // SAFETY: sid is owned by the token buffer and out is local storage.
        let converted = unsafe { ConvertSidToStringSidW(sid, &mut text) };
        if converted == 0 || text.is_null() {
            return Err(Error::credential("Cannot identify current Windows user"));
        }
        let mut length = 0usize;
        // SAFETY: ConvertSidToStringSidW returns a NUL-terminated UTF-16 string.
        unsafe {
            while *text.add(length) != 0 {
                length += 1;
            }
            let result = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            Ok(result)
        }
    }

    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    struct OwnedLocal(*mut c_void);

    impl Drop for OwnedLocal {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: this guard owns memory allocated by LocalAlloc/GetSecurityInfo.
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }

    fn verify_identity(expected: FileIdentity, actual: FileIdentity) -> Result<()> {
        if expected == actual {
            Ok(())
        } else {
            Err(Error::credential("Credential file identity changed"))
        }
    }

    fn descriptor_dacl(descriptor: *mut c_void) -> Result<*mut ACL> {
        let mut present = 0i32;
        let mut defaulted = 0i32;
        let mut dacl = null_mut();
        // SAFETY: descriptor is live and outputs are local storage.
        let read = unsafe {
            GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted)
        };
        if read == 0 || present == 0 || dacl.is_null() {
            return Err(Error::credential(
                "Cannot prepare private credential permissions",
            ));
        }
        Ok(dacl)
    }

    fn acl_ace_count(dacl: *mut ACL) -> Result<u32> {
        // SAFETY: ACL_SIZE_INFORMATION is plain-old-data.
        let mut information: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: dacl is live and information is writable for its size.
        let ok = unsafe {
            GetAclInformation(
                dacl,
                (&mut information as *mut ACL_SIZE_INFORMATION).cast(),
                std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        };
        if ok == 0 {
            return Err(Error::credential("Cannot verify credential ACL"));
        }
        Ok(information.AceCount)
    }

    fn ace_signature(ace: *mut c_void) -> Result<(u8, u8, u32, *mut c_void)> {
        if ace.is_null() {
            return Err(Error::credential("Cannot verify credential ACL"));
        }
        let bytes = ace.cast::<u8>();
        // SAFETY: GetAce returns a pointer to a complete ACE header.
        let (kind, flags, size) = unsafe {
            (
                *bytes,
                *bytes.add(1),
                bytes.add(2).cast::<u16>().read_unaligned(),
            )
        };
        // The fields of an ACCESS_ALLOWED_ACE start with ACE_HEADER (4 bytes)
        // followed by Mask (4 bytes) and SidStart; a SID is at least 8 bytes.
        if kind != ACCESS_ALLOWED_ACE_TYPE || (size as usize) < 16 {
            return Err(Error::credential("Cannot verify credential ACL"));
        }
        // SAFETY: the ACE size covers the mask and SID fields read here.
        let (mask, sid) = unsafe {
            (
                bytes.add(4).cast::<u32>().read_unaligned(),
                bytes.add(8).cast::<c_void>(),
            )
        };
        Ok((kind, flags, mask, sid))
    }

    fn verify_private_acl(expected_sd: *mut c_void, actual_sd: *mut c_void) -> Result<()> {
        let mut control = 0u16;
        let mut revision = 0u32;
        // SAFETY: actual_sd is a valid security descriptor for this call.
        let ok = unsafe { GetSecurityDescriptorControl(actual_sd, &mut control, &mut revision) };
        if ok == 0 || control & SE_DACL_PROTECTED == 0 {
            return Err(Error::credential("Cannot verify credential ACL"));
        }
        let expected = descriptor_dacl(expected_sd)?;
        let actual = descriptor_dacl(actual_sd)?;
        let expected_count = acl_ace_count(expected)?;
        let actual_count = acl_ace_count(actual)?;
        if expected_count == 0 || expected_count != actual_count {
            return Err(Error::credential("Cannot verify credential ACL"));
        }
        let mut matched = vec![false; expected_count as usize];
        for index in 0..actual_count {
            let mut ace = null_mut();
            // SAFETY: actual DACL is live and ace receives a borrowed ACE pointer.
            if unsafe { GetAce(actual, index, &mut ace) } == 0 || ace.is_null() {
                return Err(Error::credential("Cannot verify credential ACL"));
            }
            let (kind, flags, mask, sid) = ace_signature(ace)?;
            let mut found = None;
            for expected_index in 0..expected_count {
                if matched[expected_index as usize] {
                    continue;
                }
                let mut expected_ace = null_mut();
                // SAFETY: expected DACL is live and index is in range.
                if unsafe { GetAce(expected, expected_index, &mut expected_ace) } == 0
                    || expected_ace.is_null()
                {
                    return Err(Error::credential("Cannot verify credential ACL"));
                }
                let (other_kind, other_flags, other_mask, other_sid) = ace_signature(expected_ace)?;
                // SAFETY: both SID pointers are valid for the duration of the ACL.
                if kind == other_kind
                    && flags == other_flags
                    && mask == other_mask
                    && unsafe { EqualSid(sid, other_sid) } != 0
                {
                    found = Some(expected_index);
                    break;
                }
            }
            let Some(found) = found else {
                return Err(Error::credential("Cannot verify credential ACL"));
            };
            matched[found as usize] = true;
        }
        if !matched.iter().all(|value| *value) {
            return Err(Error::credential("Cannot verify credential ACL"));
        }
        Ok(())
    }

    fn read_verified_acl(handle: *mut c_void, expected_sd: *mut c_void) -> Result<()> {
        let mut actual_sd_ptr = null_mut();
        // SAFETY: handle is live and actual_sd_ptr receives an owned descriptor.
        let status = unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut actual_sd_ptr,
            )
        };
        if status != 0 || actual_sd_ptr.is_null() {
            return Err(Error::credential("Cannot verify credential ACL"));
        }
        let actual_sd = OwnedLocal(actual_sd_ptr);
        verify_private_acl(expected_sd, actual_sd.0)
    }

    fn open_private(path: &Path) -> Result<File> {
        let file = OpenOptions::new()
            .access_mode(WRITE_DAC | READ_CONTROL | FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| Error::credential("Cannot restrict credential permissions"))?;
        let metadata = file.metadata()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(Error::credential(
                "Credential path contains a link or reparse point",
            ));
        }
        Ok(file)
    }
    pub fn secure_path(path: &Path) -> Result<()> {
        let first = open_private(path)?;
        let identity_before = file_identity(&first)?;
        let sid = current_sid()?;
        let inherit = if first.metadata()?.is_dir() {
            "OICI"
        } else {
            ""
        };
        let sddl = format!("D:P(A;{inherit};FA;;;{sid})(A;{inherit};FA;;;SY)(A;{inherit};FA;;;BA)");
        let sddl_wide = wide(&sddl);
        let mut descriptor_ptr = null_mut();
        // SAFETY: sddl is NUL-terminated and descriptor_ptr is local out storage.
        let converted = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_wide.as_ptr(),
                1,
                &mut descriptor_ptr,
                null_mut(),
            )
        };
        if converted == 0 || descriptor_ptr.is_null() {
            return Err(Error::credential(
                "Cannot prepare private credential permissions",
            ));
        }
        let descriptor = OwnedLocal(descriptor_ptr);
        let expected_dacl = descriptor_dacl(descriptor.0)?;
        // SAFETY: first owns a live handle and descriptor owns the DACL passed in.
        let status = unsafe {
            SetSecurityInfo(
                first.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                expected_dacl,
                null_mut(),
            )
        };
        if status != 0 {
            return Err(Error::credential("Cannot restrict credential permissions"));
        }

        verify_identity(identity_before, file_identity(&first)?)?;
        read_verified_acl(first.as_raw_handle(), descriptor.0)?;
        let second = open_private(path)?;
        verify_identity(identity_before, file_identity(&second)?)?;
        read_verified_acl(second.as_raw_handle(), descriptor.0)
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        fn descriptor(sddl: &str) -> OwnedLocal {
            let sddl_wide = wide(sddl);
            let mut pointer = null_mut();
            // SAFETY: sddl_wide is NUL-terminated and pointer is local storage.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl_wide.as_ptr(),
                    1,
                    &mut pointer,
                    null_mut(),
                )
            };
            assert_ne!(ok, 0);
            assert!(!pointer.is_null());
            OwnedLocal(pointer)
        }

        #[test]
        fn identity_and_acl_checks_reject_mismatches() {
            let identity = FileIdentity {
                volume_serial: 1,
                creation_time: 2,
                file_index: 3,
            };
            assert!(verify_identity(identity, identity).is_ok());
            let error = verify_identity(
                identity,
                FileIdentity {
                    file_index: 4,
                    ..identity
                },
            )
            .expect_err("identity mismatch must fail");
            assert!(error.to_string().contains("identity"));

            let expected = descriptor("D:P(A;;FA;;;WD)");
            let same = descriptor("D:P(A;;FA;;;WD)");
            assert!(verify_private_acl(expected.0, same.0).is_ok());
            let different = descriptor("D:P(A;;FA;;;WD)(A;;FA;;;SY)");
            let error =
                verify_private_acl(expected.0, different.0).expect_err("extra ACE must fail");
            assert!(error.to_string().contains("ACL"));
            let unprotected = descriptor("D:(A;;FA;;;WD)");
            let error = verify_private_acl(expected.0, unprotected.0)
                .expect_err("unprotected DACL must fail");
            assert!(error.to_string().contains("ACL"));
            let wrong_rights = descriptor("D:P(A;;FR;;;WD)");
            let error =
                verify_private_acl(expected.0, wrong_rights.0).expect_err("wrong mask must fail");
            assert!(error.to_string().contains("ACL"));
        }
    }
    /// Exclusive, share-none handle used for the credential store and the
    /// continuation ledger. Closing the handle releases the lock.
    pub struct FileLock {
        _file: File,
    }

    impl FileLock {
        pub fn acquire(path: &Path) -> Result<Self> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
                .map_err(|_| {
                    Error::credential(
                        "Credential store is busy; retry after the current operation finishes",
                    )
                })?;
            let metadata = crate::atomic::checked_metadata(&file)?;
            if !metadata.is_file() {
                return Err(Error::credential("Credential lock is not a file"));
            }
            Ok(Self { _file: file })
        }
    }

    pub fn random_bytes(buffer: &mut [u8]) -> Result<()> {
        if buffer.is_empty() {
            return Ok(());
        }
        for chunk in buffer.chunks_mut(1 << 20) {
            let length = u32::try_from(chunk.len())
                .map_err(|_| Error::credential("Random request is too large"))?;
            // SAFETY: chunk is writable for `length` bytes; null algorithm with
            // the system preferred RNG flag is the documented usage.
            let status = unsafe {
                BCryptGenRandom(
                    null_mut(),
                    chunk.as_mut_ptr(),
                    length,
                    BCRYPT_USE_SYSTEM_PREFERRED_RNG,
                )
            };
            if status != 0 {
                return Err(Error::credential("Cannot generate random bytes"));
            }
        }
        Ok(())
    }

    fn file_information(file: &File) -> std::io::Result<ByHandleFileInformation> {
        // SAFETY: fully zeroed POD structure matching BY_HANDLE_FILE_INFORMATION.
        let mut information: ByHandleFileInformation = unsafe { std::mem::zeroed() };
        // SAFETY: handle is live and information points to writable storage.
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(information)
    }

    pub fn hard_link_count(file: &File) -> std::io::Result<u32> {
        Ok(file_information(file)?.nNumberOfLinks)
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub struct FileIdentity {
        volume_serial: u32,
        file_index: u64,
        creation_time: u64,
    }

    /// Read the identity of an open file without reading any of its contents.
    pub fn file_identity(file: &File) -> std::io::Result<FileIdentity> {
        let information = file_information(file)?;
        Ok(FileIdentity {
            volume_serial: information.dwVolumeSerialNumber,
            file_index: (u64::from(information.nFileIndexHigh) << 32)
                | u64::from(information.nFileIndexLow),
            creation_time: (u64::from(information.ftCreationTime.dwHighDateTime) << 32)
                | u64::from(information.ftCreationTime.dwLowDateTime),
        })
    }

    static FALLBACK_COUNTER: AtomicU64 = AtomicU64::new(0);

    pub fn fallback_seed(buffer: &mut [u8]) {
        let mut seed = [0u8; 32];
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let counter = FALLBACK_COUNTER.fetch_add(1, Ordering::Relaxed);
        seed[..16].copy_from_slice(&now.to_le_bytes());
        seed[16..20].copy_from_slice(&std::process::id().to_le_bytes());
        seed[20..28].copy_from_slice(&counter.to_le_bytes());
        let mut offset = 0;
        let mut block = 0u64;
        while offset < buffer.len() {
            let mut hasher = crate::sha256::Sha256::new();
            hasher.update(&seed);
            hasher.update(&block.to_le_bytes());
            let digest = hasher.finalize();
            let take = (buffer.len() - offset).min(digest.len());
            buffer[offset..offset + take].copy_from_slice(&digest[..take]);
            offset += take;
            block += 1;
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    pub fn dpapi_protect(_data: &[u8]) -> Result<Vec<u8>> {
        Err(Error::Unsupported(
            "Windows credential protection is required",
        ))
    }

    pub fn dpapi_unprotect(_data: &[u8]) -> Result<Vec<u8>> {
        Err(Error::Unsupported(
            "Windows credential protection is required",
        ))
    }

    pub fn secure_path(_path: &Path) -> Result<()> {
        Ok(())
    }

    pub struct FileLock;
    impl FileLock {
        pub fn acquire(_path: &Path) -> Result<Self> {
            Ok(Self)
        }
    }

    pub fn random_bytes(buffer: &mut [u8]) -> Result<()> {
        fallback_seed(buffer);
        Ok(())
    }

    static FALLBACK_COUNTER: AtomicU64 = AtomicU64::new(0);

    pub fn fallback_seed(buffer: &mut [u8]) {
        let mut seed = [0u8; 32];
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let counter = FALLBACK_COUNTER.fetch_add(1, Ordering::Relaxed);
        seed[..16].copy_from_slice(&now.to_le_bytes());
        seed[16..20].copy_from_slice(&std::process::id().to_le_bytes());
        seed[20..28].copy_from_slice(&counter.to_le_bytes());
        let mut offset = 0;
        let mut block = 0u64;
        while offset < buffer.len() {
            let mut hasher = crate::sha256::Sha256::new();
            hasher.update(&seed);
            hasher.update(&block.to_le_bytes());
            let digest = hasher.finalize();
            let take = (buffer.len() - offset).min(digest.len());
            buffer[offset..offset + take].copy_from_slice(&digest[..take]);
            offset += take;
            block += 1;
        }
    }
}

pub use platform::*;

pub fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    if random_bytes(&mut buffer).is_err() {
        fallback_seed(&mut buffer);
    }
    crate::sha256::hex(&buffer)
}

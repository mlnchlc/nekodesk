//! Server passwords in the macOS Keychain: service "nekodesk", account the server's address.
//! These calls can wait for the user to allow access, so they are kept off the main thread.

#[cfg(target_os = "macos")]
mod imp {
    use security_framework::passwords::{
        delete_generic_password, generic_password, set_generic_password, PasswordOptions,
    };

    const SERVICE: &str = "nekodesk";
    const NOT_FOUND: i32 = -25300; // errSecItemNotFound

    pub fn get(account: &str) -> Result<Option<String>, String> {
        match generic_password(PasswordOptions::new_generic_password(SERVICE, account)) {
            Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|e| e.to_string()),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn set(account: &str, password: &str) -> Result<(), String> {
        set_generic_password(SERVICE, account, password.as_bytes()).map_err(|e| e.to_string())
    }

    pub fn delete(account: &str) -> Result<(), String> {
        match delete_generic_password(SERVICE, account) {
            Err(e) if e.code() != NOT_FOUND => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

/// Elsewhere there is nothing to store passwords in.
#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn get(_: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    pub fn set(_: &str, _: &str) -> Result<(), String> {
        Err("passwords can only be saved on macOS".into())
    }

    pub fn delete(_: &str) -> Result<(), String> {
        Ok(())
    }
}

pub use imp::{delete, get, set};

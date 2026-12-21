//! Foreign callbacks are observers, not part of the operation they observe.
#![forbid(unsafe_code)]

#[doc(hidden)]
pub mod boundary;

#[cfg(all(target_os = "ios", target_env = "sim", not(debug_assertions)))]
pub mod timing;

/// Declare a component-local error for a fallible UniFFI callback.
///
/// Use it as the error in a callback method's `Result`. UniFFI can then
/// convert even an *unexpected* exception from the foreign implementation
/// into a Rust error instead of panicking. Keep the native exception detail
/// out of the error value (it can contain arbitrary application data).
#[macro_export]
macro_rules! callback_error {
    ($vis:vis $name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, ::uniffi::Error)]
        $vis enum $name {
            Failed,
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str("foreign callback failed")
            }
        }

        impl ::std::error::Error for $name {}

        impl From<::uniffi::UnexpectedUniFFICallbackError> for $name {
            fn from(_: ::uniffi::UnexpectedUniFFICallbackError) -> Self {
                Self::Failed
            }
        }
    };
}

#[cfg(test)]
::uniffi::setup_scaffolding!();

#[cfg(test)]
mod tests {
    use super::UniFfiTag;
    callback_error!(pub TestCallbackError);

    #[test]
    fn unexpected_callback_failure_is_an_error_not_a_panic() {
        use uniffi::LiftReturn;
        let result = <Result<(), TestCallbackError> as LiftReturn<UniFfiTag>>::handle_callback_unexpected_error(
            ::uniffi::UnexpectedUniFFICallbackError::new("foreign exception with private detail"),
        );
        assert_eq!(result, Err(TestCallbackError::Failed));
        assert_eq!(result.unwrap_err().to_string(), "foreign callback failed");
    }
}

//! Property visibility. Only the owner's `user.*` namespace is edited in-app;
//! `wiki.*` and other apps' namespaces are bookkeeping.

pub fn is_visible_property(namespace: &str, _key: &str) -> bool {
    namespace == "user"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_user_namespace_is_visible() {
        assert!(is_visible_property("user", "status"));
        assert!(!is_visible_property("wiki", "template"));
        assert!(!is_visible_property("capture", "x"));
    }
}

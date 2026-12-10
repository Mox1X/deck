use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

pub fn search_key(value: &str) -> String {
    value.nfkc().case_fold().nfkc().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folds_compatibility_case_and_composed_forms() {
        assert_eq!(search_key("Straße"), search_key("STRASSE"));
        assert_eq!(search_key("КИЇВ"), search_key("київ"));
        assert_eq!(search_key("Cafe\u{301}"), search_key("Café"));
        assert_eq!(search_key("ﬁle"), "file");
    }
}

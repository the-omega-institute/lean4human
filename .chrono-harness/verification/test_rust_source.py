import unittest

from rust_source import check_source, inspect_source


PATH = "api/src/policy.rs"
CONTRACT = b"#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures result == n + 1,))]"
RULE = b"pub fn next(n: u8) -> u8 { n + 1 }"


class RustSourceTests(unittest.TestCase):
    def test_ghost_only_witness_and_extensional_equality(self):
        source = b"""
            #[cfg(verus_keep_ghost)]
            verus! { fn witness() { let proof = true; assert(proof); } }
            #[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r@ =~= v@,))]
            fn identity(v: Vec<u8>) -> Vec<u8> { v }
            fn missing() -> bool { false }
        """
        functions = inspect_source(PATH, source)
        self.assertEqual([(f.name, f.has_contract) for f in functions],
                         [("identity", True), ("missing", False)])

    def test_reports_new_function_in_registered_root(self):
        source = CONTRACT + RULE + b"\nfn new_decision() -> bool { true }"
        digest = inspect_source(PATH, source)[1].fingerprint
        self.assertEqual(check_source(PATH, source, True), [
            f"{PATH}:2: new_decision: missing a production Verus ensures contract (source sha256: {digest})"
        ])
        self.assertIn("next: register", check_source(PATH, CONTRACT + RULE, False)[0])

    def test_contract_belongs_to_its_function_and_ghost_configuration(self):
        for attr in (
            b'/// #[verus_spec(ensures true)]\n',
            b'#[doc = "verus_spec(ensures ok)"]',
            b'#[cfg_attr(test, verus_spec(result => ensures result > 0))]',
            b'#[cfg_attr(verus_keep_ghost, verus_spec(result => requires input.ensures()))]',
            b'#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures,))]',
            b'#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures true,))]',
            b'#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures (true),))]',
            b'#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures true, decreases n,))]',
        ):
            with self.subTest(attr=attr):
                self.assertFalse(inspect_source(PATH, attr + RULE)[0].has_contract)
        both = b"#[cfg_attr(verus_keep_ghost, verus_spec(r => requires n < 255, ensures r == n + 1,))]"
        self.assertTrue(inspect_source(PATH, both + RULE)[0].has_contract)

    def test_methods_nested_functions_and_test_only_items(self):
        source = b"""
        trait T { fn provided() -> u8 { 2 } fn abstract_method(); }
        impl T for A { fn provided() -> u8 { fn local() -> u8 { 3 } local() } }
        mod live { pub fn result() -> bool { false } }
        #[cfg(test)] mod tests { fn check() {} }
        mod more_tests { #![cfg(test)] fn check() {} }
        #[test] fn unit_test() {}
        """
        names = [f.name for f in inspect_source(PATH, source)]
        self.assertEqual(names, ["T::provided", "<A as T>::provided", "<A as T>::provided::local",
                                 "live::result"])

    def test_native_verus_checks_exec_functions_and_skips_ghost_helpers(self):
        source = b"""mod rules {
        vstd::prelude::verus! {
            pub open spec fn is_allowed(age: u8) -> bool { age >= 18 }
            proof fn lemma() ensures is_allowed(20) {}
            pub exec fn allowed(age: u8) -> (ok: bool)
                ensures ok == is_allowed(age), { age >= 18 }
            fn other(age: u8) -> bool { age < 18 }
        } }"""
        funcs = inspect_source(PATH, source)
        self.assertEqual([(f.name, f.line, f.has_contract) for f in funcs],
                         [("rules::allowed", 5, True), ("rules::other", 7, False)])
        self.assertEqual(len(check_source(PATH, source, True)), 1)

    def test_native_ensures_is_attached_to_the_executable_function(self):
        source = b"""verus! {
            fn yes(x:u8) -> (r:u8) ensures r == x, {x}
            fn vacuous(x:u8) -> (r:u8) ensures true, decreases x, {x}
            #[verifier::external_body]
            fn assumed(x:u8) -> (r:u8) ensures r == x, {unimplemented!()}
        }"""
        self.assertEqual([f.has_contract for f in inspect_source(PATH, source)], [True, False, False])
        self.assertIn("yes: register", check_source(PATH, source, False)[0])

    def boundary(self, source=RULE):
        digest = inspect_source(PATH, source)[0].fingerprint.encode()
        return b"// verus-boundary " + digest + b" Formats the HTTP response.\n"

    def test_fingerprint_exempts_only_original_syntax(self):
        marker = self.boundary()
        doc = b"/* doc */\n"
        self.assertEqual(check_source(PATH, doc + marker + RULE.replace(b"n + 1", b"n/*why*/+1"), False), [])
        for change in [RULE.replace(b"1", b"2"), b"#[inline]\n" + RULE, RULE.replace(b"next", b"skip")]:
            with self.subTest(change=change):
                self.assertIn("boundary fingerprint no longer matches", check_source(PATH, marker + change, False)[0])
        self.assertIn("already has a Verus contract", check_source(PATH, marker + CONTRACT + RULE, True)[0])

    def test_only_the_adjacent_function_receives_the_boundary(self):
        decl = b"#[inline]\n" + RULE
        marker = self.boundary(decl)
        self.assertEqual(check_source(PATH, b"impl App {\n" + marker + decl + b"\n}", False), [])
        self.assertEqual(check_source(PATH, marker + b"/// API adapter.\n" + decl, False), [])
        after_attr = b"#[inline]\n" + marker + RULE
        self.assertEqual(check_source(PATH, after_attr, False), [])
        for target in (b"mod app { " + decl + b"}", b"impl App { " + decl + b"}",
                       b"\n" + decl, b"// other comment\n" + decl, b"", b"#[test]\n" + RULE):
            with self.subTest(target=target):
                self.assertTrue(check_source(PATH, marker + target, False))
        self.assertTrue(check_source(PATH, b"const N:u8=2; " + marker + RULE, False))
        # The Verus parser groups outer attributes with declarations.
        native = b"verus! {\n" + marker + decl + b"\n}"
        native_digest = inspect_source(PATH, b"verus! {\n" + decl + b"\n}")[0].fingerprint.encode()
        native = native.replace(marker.split()[2], native_digest)
        self.assertEqual(check_source(PATH, native, False), [])

    def test_malformed_duplicate_and_spoofed_boundaries(self):
        digest = inspect_source(PATH, RULE)[0].fingerprint.encode()
        marker = self.boundary()
        for broken in [marker + marker, marker.replace(digest, digest.upper()), marker.replace(digest, b"abc"),
                       b"// verus-boundary " + digest + b"   \n", marker.replace(b"// ", b"//"),
                       b'#[doc = "verus-boundary ' + digest + b' reason"]\n',
                       b'// other verus-boundary ' + digest + b' reason\n',
                       b'/* verus-boundary ' + digest + b' reason */\n']:
            with self.subTest(broken=broken):
                self.assertTrue(check_source(PATH, broken + RULE, False))

    def test_string_and_macro_contents_do_not_create_contracts_or_functions(self):
        source = b'fn text() -> String { format!(r#"fn abc() {{ /* x */ }}"#) }'
        self.assertEqual([f.name for f in inspect_source(PATH, source)], ["text"])
        helper = b"macro_rules! call { ($e:expr) => { $e } } fn f() -> bool { call!(true) }"
        self.assertEqual([f.name for f in inspect_source(PATH, helper)], ["f"])
        first = inspect_source(PATH, b'fn f() -> String { "a b".into() }')[0]
        second = inspect_source(PATH, b'fn f() -> String { "ab".into() }')[0]
        self.assertNotEqual(first.fingerprint, second.fingerprint)

    def test_parse_errors_and_module_item_generators_fail_closed(self):
        for source in [b"fn new_rule(", b'include!("decisions.rs");', b"declare_rules!();",
                       b"mod inner { declare_rules! {} }",
                       b"macro_rules! new_rules { () => { fn check() {} } } new_rules!();"]:
            with self.subTest(source=source):
                self.assertIn(PATH, check_source(PATH, source, False)[0])

    def test_conditionally_excluded_production_function_is_not_evidence(self):
        for source in (b"#[cfg(windows)]" + CONTRACT + RULE,
                       b"#[cfg(windows)] mod rules {" + CONTRACT + RULE + b"}",
                       b"#![cfg(windows)]" + CONTRACT + RULE,
                       b"#[cfg_attr(verus_keep_ghost, cfg(any()))]" + CONTRACT + RULE,
                       b"#[cfg_attr(verus_keep_ghost, cfg_attr(unix, cfg(any())))]" + CONTRACT + RULE):
            with self.subTest(source=source):
                self.assertFalse(inspect_source(PATH, source)[0].has_contract)
        self.assertTrue(inspect_source(PATH, b"#[cfg(not(test))]" + CONTRACT + RULE)[0].has_contract)
        # wasm export changes only the symbol name, not the verified function.
        source = b'#[cfg_attr(target_arch = "wasm32", no_mangle)]' + CONTRACT + RULE
        self.assertTrue(inspect_source(PATH, source)[0].has_contract)


if __name__ == "__main__":
    unittest.main()

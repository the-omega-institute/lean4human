"""Find production functions and their Verus contracts in the Rust syntax tree."""
from dataclasses import dataclass
from hashlib import sha256
import re

from tree_sitter import Language, Parser
import tree_sitter_rust
import tree_sitter_verus


RUST = Language(tree_sitter_rust.language())
VERUS = Language(tree_sitter_verus.language())
COMMENTS = {"line_comment", "block_comment"}


@dataclass(frozen=True)
class Function:
    name: str
    line: int
    has_contract: bool
    fingerprint: str
    boundary_fingerprint: str | None


def tokens(node):
    """Rust tokens, keeping literal contents and ignoring formatting and comments."""
    if node.type in COMMENTS:
        return
    if not node.children or node.type.endswith("_literal"):
        yield node.text
        return
    for child in node.children:
        yield from tokens(child)


def fingerprint(nodes):
    digest = sha256()
    for node in nodes:
        for token in tokens(node):
            digest.update(len(token).to_bytes(8, "big"))
            digest.update(token)
    return digest.hexdigest()


def argument_nodes(attribute):
    arguments = attribute.child_by_field_name("arguments")
    if not arguments:
        return []
    return [n for n in arguments.children[1:-1] if n.type not in COMMENTS]


def has_ensures(attribute):
    """Read the clause on #[cfg_attr(verus_keep_ghost, verus_spec(...))]."""
    if attribute.named_children[0].text != b"cfg_attr":
        return False
    args = argument_nodes(attribute)
    if (len(args) != 4 or [n.text for n in args[:3]] != [b"verus_keep_ghost", b",", b"verus_spec"]
            or args[3].type != "token_tree"):
        return False
    clauses = [n for n in args[3].children[1:-1] if n.type not in COMMENTS]
    for i, node in enumerate(clauses):
        if node.text != b"ensures" or (i and clauses[i - 1].text not in {b"=>", b","}):
            continue
        # Verus can follow postconditions with other clauses.
        for value in clauses[i + 1:]:
            if value.text in {b"decreases", b"opens_invariants", b"no_unwind", b"returns"}:
                break
            if any(t not in {b"(", b")", b",", b"true"} for t in tokens(value)):
                return True
        return False
    return False


def attribute_name(attribute):
    return b"".join(tokens(attribute.named_children[0]))


def verification_or_test_only(attributes):
    return any(attribute_name(a) == b"test" or
               (attribute_name(a) == b"cfg" and [n.text for n in argument_nodes(a)] in ([b"test"], [b"verus_keep_ghost"]))
               for a in attributes)


def can_exclude(attribute):
    name = attribute_name(attribute)
    if name == b"cfg":
        return list(tokens(attribute)) != [b"cfg", b"(", b"not", b"(", b"test", b")", b")"]
    if name == b"cfg_attr":
        # Nested cfg_attr may also exclude the item during the proof build.
        args = argument_nodes(attribute)
        comma = next((i for i, node in enumerate(args) if node.text == b","), len(args))
        return any(t in {b"cfg", b"external", b"external_body", b"verify"}
                   for node in args[comma + 1:] for t in tokens(node))
    return name in {b"verifier::external", b"verifier::external_body", b"verifier::verify"}


def ghost_function(node):
    return any(c.type == "function_mode" and any(t in {b"spec", b"proof"} for t in tokens(c))
               for c in node.named_children)


def native_ensures(function):
    for qualifier in function.named_children:
        if qualifier.type == "fn_qualifier":
            for clause in qualifier.named_children:
                if clause.type == "ensures_clause" and any(
                        t not in {b"(", b")", b"true", b","} for expr in clause.named_children
                        for t in tokens(expr)):
                    return True
    return False


def scope_name(node):
    if node.type in {"function_item", "mod_item", "trait_item"}:
        return node.child_by_field_name("name").text.decode()
    if node.type == "impl_item":
        ty = b"".join(tokens(node.child_by_field_name("type"))).decode()
        trait = node.child_by_field_name("trait")
        if trait:
            return f"<{ty} as {b''.join(tokens(trait)).decode()}>"
        return ty
    return None


def parsed(path, source, language, offset=0):
    root = Parser(language).parse(source).root_node
    if root.has_error:
        error = root
        while any(child.has_error for child in error.children):
            error = next(child for child in error.children if child.has_error)
        line = offset + error.start_point.row + 1
        raise ValueError(f"{path}:{line}: could not parse production Rust/Verus syntax")
    return root


def declaration_children(parent):
    # The Verus grammar groups outer attributes with their item. Normalize both
    # grammars to the same lexical siblings without passing markers into scopes.
    for node in parent.named_children:
        if node.type == "declaration_with_attrs":
            yield from node.named_children
        else:
            yield node


def inline_boundaries(children, lines, path, offset):
    attached = {}
    for i, node in enumerate(children):
        if node.type != "line_comment" or not node.text[2:].lstrip().startswith(b"verus-boundary"):
            continue
        row, col = node.start_point
        location = f"{path}:{offset + row + 1}"
        marker = re.fullmatch(rb"// verus-boundary ([0-9a-f]{64}) (.+)", node.text.rstrip(b"\r"))
        if not marker or not marker[2].decode().strip():
            raise ValueError(f"{location}: expected // verus-boundary <sha256> <reason>")
        if lines[offset + row][:col].strip():
            raise ValueError(f"{location}: put the boundary annotation on its own line")
        last_row = row
        function = None
        for index in range(i + 1, len(children)):
            item = children[index]
            if item.start_point.row > last_row + 1:
                break
            # An outer Rust doc comment is an attribute of the following item.
            if item.type == "attribute_item" or any(
                    c.type == "outer_doc_comment_marker" for c in item.named_children):
                last_row = item.end_point.row - int(item.end_point.column == 0)
                continue
            if item.type == "function_item":
                function = item
            elif item.type == "line_comment" and item.text[2:].lstrip().startswith(b"verus-boundary"):
                raise ValueError(f"{location}: duplicate boundary annotation")
            break
        if function is None:
            raise ValueError(f"{location}: boundary annotation must immediately precede a production function")
        attached[function.id] = marker[1].decode()
    return attached


def inspect_source(path: str, source: bytes) -> list[Function]:
    found = []
    names = set()
    lines = source.split(b"\n")

    def visit(parent, scope, enclosing, offset=0):
        children = list(declaration_children(parent))
        inner = [n.named_children[0] for n in children if n.type == "inner_attribute_item"]
        if verification_or_test_only(inner):
            return
        enclosing = enclosing + inner
        boundaries = inline_boundaries(children, lines, path, offset)
        pending = []
        for child in children:
            if child.type in COMMENTS or child.type == "inner_attribute_item":
                continue
            if child.type == "attribute_item":
                pending.append(child.named_children[0])
                continue
            attrs, pending = pending, []
            boundary = boundaries.get(child.id)
            if verification_or_test_only(attrs) or (child.type == "function_item" and ghost_function(child)):
                if boundary:
                    raise ValueError(f"{path}:{offset + child.start_point.row + 1}: boundary annotation "
                                     "requires an executable production function")
                continue
            context = enclosing + attrs
            name = scope_name(child)
            child_scope = [*scope, name] if name is not None else scope
            line = offset + child.start_point.row + 1
            if child.type == "function_item":
                qualified = "::".join(child_scope)
                if qualified in names:
                    raise ValueError(f"{path}:{line}: ambiguous production function {qualified}")
                names.add(qualified)
                postcondition = native_ensures(child) or any(map(has_ensures, attrs))
                covered = postcondition and not any(map(can_exclude, context))
                found.append(Function(qualified, line, covered, fingerprint([*context, child]), boundary))
            if child.type == "macro_invocation":
                macro = child.child_by_field_name("macro").text.split(b"::")[-1]
                if macro == b"verus":
                    contents = child.named_children[-1]
                    start = offset + contents.start_point.row
                    block = parsed(path, b"verus!{" + contents.text[1:-1] + b"}", VERUS, start)
                    if not any(item.type == "verus_block" for item in block.named_children):
                        raise ValueError(f"{path}:{line}: could not parse verus! items")
                    visit(block, child_scope, context, start)
                    continue
                item_parent = parent.parent if parent.type == "expression_statement" else parent
                if item_parent.type in {"source_file", "declaration_list", "declaration_with_attrs", "verus_block"} or macro == b"include":
                    raise ValueError(f"{path}:{line}: cannot enumerate functions from {macro.decode()}!; "
                                     "declare production functions directly in the registered Rust source")
                continue
            if child.type == "macro_definition":
                # Declarations produce no items until invoked. Item-position calls
                # are checked above; expression macros expand inside the caller.
                continue
            if child.named_child_count:
                visit(child, child_scope, context, offset)

    root = Parser(RUST).parse(source).root_node
    if root.has_error:
        def errors_in_verus_attributes(node):
            if node.type == "attribute":
                args = argument_nodes(node)
                return (attribute_name(node) == b"cfg_attr" and
                        [n.text for n in args[:3]] == [b"verus_keep_ghost", b",", b"verus_spec"])
            children = [child for child in node.children if child.has_error]
            return bool(children) and all(errors_in_verus_attributes(child) for child in children)

        # Verus attributes may contain tokens (such as =~=) outside the Rust grammar.
        root = parsed(path, source, VERUS if errors_in_verus_attributes(root) else RUST)
    visit(root, [], [])
    return found


def check_source(path: str, source: bytes, verified: bool) -> list[str]:
    try:
        functions = inspect_source(path, source)
    except ValueError as error:
        return [str(error)]
    errors = []
    for function in functions:
        if function.has_contract:
            if function.boundary_fingerprint:
                errors.append(f"{path}:{function.line}: {function.name}: already has a Verus contract; "
                              "remove the boundary annotation")
            if not verified:
                errors.append(f"{path}:{function.line}: {function.name}: register the production "
                              "source with its scheduled Verus operation")
        elif function.boundary_fingerprint:
            if function.fingerprint != function.boundary_fingerprint:
                errors.append(f"{path}:{function.line}: {function.name}: boundary fingerprint no longer matches "
                              f"(source sha256: {function.fingerprint})")
        else:
            errors.append(f"{path}:{function.line}: {function.name}: missing a production Verus ensures contract "
                          f"(source sha256: {function.fingerprint})")
    return errors

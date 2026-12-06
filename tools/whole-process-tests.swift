// The compiler's own reading behind `cargo xtask swift-whole-process` (`rust/xtask/src/whole_process.rs`):
// for every file it is given, one pass of the compiler's parser says which declarations the file holds and
// of what kind, and which `@Test` functions carry the trait named by `--trait`. Kind is what the compiler
// itself calls a declaration, so only an enclosing type or extension owns the tests written inside it, and
// a function is a test candidate whoever else is written inside its body: a test that keeps a helper to
// itself is one test, not a suite. An extension of `Outer.Inner` owns the same suite as `Inner` written
// inside `Outer`, so its owner is written the same `/` path the nested declaration writes and not with
// dots: `-only-testing` names each nesting level its own component and a dotted owner matches no test,
// and one test keeps one identifier however it is written. The owner is built from the extended type's
// own names, never from the text written among them, so a comment inside the type is trivia and changes
// no identifier; a shape those names do not spell — a generic argument, an optional, a composition —
// nests no suite a run could name, and a first name spelt like the caller's `--module` could name a type
// of that name as easily as the module, which only a type table tells apart: both are refused by name,
// never guessed at. The arguments of a
// `Test` attribute are read as the expressions they are — a `)` inside a comment or a display name is
// punctuation of text, never the end of the attribute, and the trait counts only where it stands as an
// expression, so its name spelt in prose or in a comment marks nothing — and an escaped identifier names
// the trait its unescaped name is, backticks being spelling and no part of the name. Anything this
// reading cannot turn into an identifier is refused by name, never passed over as unmarked: a test left
// off the list in silence would run in no check at all. That refusal covers a marked declaration standing
// inside a conditional compilation block: this list is read once and asked of every destination, and what
// an `#if` compiles is a question of the build, not of the source. And the reading accounts for every
// mention of the trait's name — every token the parser reads as that identifier, comments and string
// literals holding text and no identifier: each stands in a test this reading enrols, through that test's
// own attribute, or at the trait's own declaration, and one standing where nothing answers for it refuses
// the file naming the line. That is the answer for any shape this reading does not model — a `Test`
// attribute an `#if` wraps among the attributes, an expression of the name handed to a different
// attribute — which fail closed as refusals instead of passing as unmarked.
//
// The answers are tab-separated lines, the file first, as `tools/guide-swift-lines.swift` answers:
//   S <file>                    the file was read and all of it answered
//   T <file> <suites>/<name>()  one test carrying the trait, named under its suites
//   E <file> <reason>           the file is refused: nothing read from it can be trusted
//
// The gate runs this helper with the swift-syntax the pinned Xcode's toolchain carries (AGENTS.md §10),
// through the launcher in `rust/xtask/src/swift_syntax.rs`, the way it runs the guide helper.

import Foundation
import SwiftParser
import SwiftSyntax

/// One file's reading: the tests carrying the trait, each named under the suites it sits in, and the
/// refusal that ended the reading if there was one. A single thing the reading cannot answer refuses the
/// whole file, because the list this answers into is read as whole.
final class WholeProcessReader: SyntaxAnyVisitor {
    private let trait: String
    private let module: String
    private var suites: [String] = []
    private var bodyDepth = 0
    private var conditionalDepth = 0
    private var accounted: Set<AbsolutePosition> = []
    private(set) var tests: [String] = []
    private(set) var refusal: String?

    init(trait: String, module: String) {
        self.trait = trait
        self.module = module
        super.init(viewMode: .sourceAccurate)
    }

    override func visitAny(_ node: Syntax) -> SyntaxVisitorContinueKind {
        if node.is(IfConfigDeclSyntax.self) {
            conditionalDepth += 1
        }
        if let declared = traitDeclaration(node) {
            accounted.insert(declared.position)
        }
        if let suite = suiteName(node) {
            if testAttribute(in: attributes(of: node)) != nil {
                refuse("`\(suite)`", "wears `Test`, which this reading can name only for a function")
            }
            suites.append(suite)
        } else if let function = node.as(FunctionDeclSyntax.self) {
            note(node, function)
            bodyDepth += 1
        }
        return .visitChildren
    }

    override func visitAnyPost(_ node: Syntax) {
        if node.is(IfConfigDeclSyntax.self) {
            conditionalDepth -= 1
        }
        if suiteName(node) != nil {
            suites.removeLast()
        } else if node.is(FunctionDeclSyntax.self) {
            bodyDepth -= 1
        }
    }

    /// Read one function: whether it wears `Test`, and whether that attribute carries the trait. Everything
    /// carrying the trait that this reading could not turn into an identifier `xcodebuild` would run is
    /// refused here by name, and nothing is quietly passed over.
    private func note(_ node: Syntax, _ function: FunctionDeclSyntax) {
        guard let attribute = testAttribute(in: attributes(of: node)) else { return }
        guard bodyDepth == 0 else {
            refuse("`\(function.name.text)`", "wears `Test` inside a function body, where no bundle test runs")
            return
        }
        guard carriesTrait(attribute) else { return }
        guard conditionalDepth == 0 else {
            refuse(
                "`\(function.name.text)`",
                "is marked inside a conditional compilation block, which no reading can say the destination being run compiles"
            )
            return
        }
        guard function.signature.parameterClause.parameters.isEmpty else {
            refuse("`\(path(function.name.text))`", "takes parameters: no `-only-testing` identifier names such a run")
            return
        }
        guard function.body != nil else {
            refuse("`\(path(function.name.text))`", "carries the trait and holds no body to run")
            return
        }
        tests.append(path("\(function.name.text)()"))
    }

    /// Whether the arguments of one `Test` attribute carry the trait: the name reached as a member
    /// expression — the bare `.name` a trait is written as, alone or called — wherever the arguments reach,
    /// and nowhere else; text that only spells the name is no expression at all. Every member expression
    /// that carries it is a mention the reading has now answered for, and its place is kept for the account.
    private func carriesTrait(_ attribute: AttributeSyntax) -> Bool {
        guard let arguments = attribute.arguments else { return false }
        let finder = TraitFinder(viewMode: .sourceAccurate, trait: trait)
        finder.walk(arguments)
        accounted.formUnion(finder.mentions)
        return finder.found
    }

    /// The name token of a declaration that declares the trait — a binding or a function of that very name,
    /// which is how a trait is defined — where the name is the trait's own spelling and no mention of it:
    /// the one place a mention the reading needs not enrol stands accounted for.
    private func traitDeclaration(_ node: Syntax) -> TokenSyntax? {
        if let function = node.as(FunctionDeclSyntax.self), function.name.identifier?.name == trait {
            return function.name
        }
        if let variable = node.as(VariableDeclSyntax.self) {
            for binding in variable.bindings {
                guard let name = binding.pattern.as(IdentifierPatternSyntax.self)?.identifier else { continue }
                if name.identifier?.name == trait { return name }
            }
        }
        return nil
    }

    /// The line of the first token this file holds whose identifier is the trait's name and which the
    /// reading has not answered for: no listed test wore it in its own attribute, and it is no declaration
    /// of the trait. The parser reads every mention — comments and string literals hold text, not
    /// identifiers, so nothing written there is a mention to answer for — and a mention left standing here
    /// is the reading blind to a shape it did not model, which refuses the file naming the line rather
    /// than passing as unmarked.
    func firstUnaccountedMentionLine(in tree: SourceFileSyntax, spelledIn source: String) -> Int? {
        let utf8 = Array(source.utf8)
        for token in tree.tokens(viewMode: .sourceAccurate) {
            guard token.identifier?.name == trait, !accounted.contains(token.position) else { continue }
            return 1 + utf8.prefix(token.position.utf8Offset).filter { $0 == UInt8(ascii: "\n") }.count
        }
        return nil
    }

    /// The name a declaration owns the tests written inside it under, when it owns them at all: an enclosing
    /// type or an extension, named as `xcodebuild` names it — an extension by the type it extends, written
    /// one level per component the way that type nests.
    private func suiteName(_ node: Syntax) -> String? {
        if let decl = node.as(StructDeclSyntax.self) { return decl.name.text }
        if let decl = node.as(ClassDeclSyntax.self) { return decl.name.text }
        if let decl = node.as(ActorDeclSyntax.self) { return decl.name.text }
        if let decl = node.as(EnumDeclSyntax.self) { return decl.name.text }
        if let decl = node.as(ExtensionDeclSyntax.self) { return extensionOwner(decl.extendedType) }
        return nil
    }

    /// The suite one extension owns. Swift writes an extended type with dots where it nests a type inside
    /// one — `Outer.Inner` names the same suite as `Inner` written inside `Outer` — so the owner is built
    /// from the extended type's own names, one per level, and never from the text written among them: a
    /// comment there is trivia, and trivia is no part of a name. A shape those names do not spell — a
    /// generic argument, an optional, a composition — nests no suite a run could be told to make, and an
    /// extension whose first name is spelt like the module could name a type of that name, which Swift
    /// reads before the module; only a type table tells the two apart and this reading holds none, so both
    /// shapes are refused by name. One test, one identifier: the extension and the nested declaration name
    /// the same run, whichever way either is written.
    private func extensionOwner(_ extendedType: TypeSyntax) -> String? {
        var names: [String] = []
        var readWholeType = false
        var level: TypeSyntax? = extendedType
        while let current = level {
            if let member = current.as(MemberTypeSyntax.self) {
                guard let name = member.name.identifier?.name else { break }
                names.append(name)
                level = member.baseType
            } else if let simple = current.as(IdentifierTypeSyntax.self), simple.genericArgumentClause == nil {
                guard let name = simple.name.identifier?.name else { break }
                names.append(name)
                level = nil
                readWholeType = true
            } else {
                break
            }
        }
        let written = names.reversed()
        guard readWholeType else {
            return refuseOwner(extendedType, "is extended in a shape this reading names no owner from")
        }
        guard written.first != module else {
            let why = "spells the module's own name first, where a type of that name reads ahead of the module"
            return refuseOwner(extendedType, why)
        }
        return written.joined(separator: "/")
    }

    /// An extension this reading reads no owner from, refused by the extended type as written — the text
    /// names the shape here, where it is the refusal's subject and not a name the run must match.
    private func refuseOwner(_ extendedType: TypeSyntax, _ why: String) -> String? {
        refuse("`\(extendedType.trimmedDescription)`", why)
        return nil
    }

    /// The attributes written on a declaration this reader classifies, or nothing it can read them from.
    private func attributes(of node: Syntax) -> AttributeListSyntax? {
        if let decl = node.as(StructDeclSyntax.self) { return decl.attributes }
        if let decl = node.as(ClassDeclSyntax.self) { return decl.attributes }
        if let decl = node.as(ActorDeclSyntax.self) { return decl.attributes }
        if let decl = node.as(EnumDeclSyntax.self) { return decl.attributes }
        if let decl = node.as(ExtensionDeclSyntax.self) { return decl.attributes }
        if let decl = node.as(FunctionDeclSyntax.self) { return decl.attributes }
        return nil
    }

    /// The `Test` attribute of a declaration, written `@Test` or spelt from its module; the attribute's own
    /// name as written, matched whole, so no other attribute reads as a test.
    private func testAttribute(in attributes: AttributeListSyntax?) -> AttributeSyntax? {
        guard let attributes else { return nil }
        for element in attributes {
            if let attribute = element.as(AttributeSyntax.self) {
                let name = attribute.attributeName.trimmedDescription
                if name == "Test" || name == "Testing.Test" { return attribute }
            }
        }
        return nil
    }

    private func path(_ name: String) -> String {
        (suites + [name]).joined(separator: "/")
    }

    private func refuse(_ named: String, _ why: String) {
        if refusal == nil {
            refusal = "\(named) \(why)"
        }
    }
}

/// Watches the code an attribute's arguments hold for the trait: member expressions only, so a parenthesis
/// inside a comment or a string of those arguments is nothing a parenthesis ends, and the name spelt as
/// text — in a comment, or inside a display name — is no member expression and carries nothing. The name
/// is read as the compiler's own identifier, so a spelling escaped in backticks names the same trait as
/// the plain one.
final class TraitFinder: SyntaxVisitor {
    private let trait: String
    private(set) var found = false
    private(set) var mentions: [AbsolutePosition] = []

    init(viewMode: SyntaxTreeViewMode, trait: String) {
        self.trait = trait
        super.init(viewMode: viewMode)
    }

    override func visit(_ node: MemberAccessExprSyntax) -> SyntaxVisitorContinueKind {
        if node.declName.baseName.identifier?.name == trait {
            found = true
            mentions.append(node.declName.baseName.position)
        }
        return .visitChildren
    }
}

var words = CommandLine.arguments.dropFirst()
var trait = ""
var module = ""
var files: [String] = []
while let word = words.popFirst() {
    if word == "--trait" {
        trait = words.popFirst() ?? ""
        if trait.isEmpty {
            print("E\t--trait\tnames no trait to read a test by")
            exit(2)
        }
        continue
    }
    if word == "--module" {
        module = words.popFirst() ?? ""
        continue
    }
    files.append(word)
}
if trait.isEmpty {
    print("E\t--trait\tnames no trait to read a test by: the reader looks for the trait it is given")
    exit(2)
}

for file in files {
    guard let data = try? Data(contentsOf: URL(fileURLWithPath: file)) else {
        print("E\t\(file)\tholds nothing this reader could read")
        continue
    }
    guard let source = String(data: data, encoding: .utf8) else {
        print("E\t\(file)\tis not valid UTF-8, and the compiler parses nothing that is not")
        continue
    }
    let tree = Parser.parse(source: source)
    guard !tree.hasError else {
        print("E\t\(file)\tthe compiler's parser cannot read it whole, so no reading can say what tests it holds")
        continue
    }
    let reader = WholeProcessReader(trait: trait, module: module)
    reader.walk(tree)
    if let refusal = reader.refusal {
        print("E\t\(file)\t\(refusal)")
        continue
    }
    if let line = reader.firstUnaccountedMentionLine(in: tree, spelledIn: source) {
        let why = "no test it enrols wears it, and it is no declaration of the trait"
        print("E\t\(file)\tnames `\(trait)` at line \(line), which this reading accounts for nothing: \(why)")
        continue
    }
    print("S\t\(file)")
    for test in reader.tests {
        print("T\t\(file)\t\(test)")
    }
}

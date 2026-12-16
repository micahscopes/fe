# `ctfe-lexer`: Compile-Time Lexer, Parser, and Interface Tables in Fe

This ingot demonstrates writing hosted-language front-ends directly in Fe `const fn` over byte string literals (`b"..."`), with zero runtime parsing overhead.

## What it shows

1. **Shared compile-time scanner (`src/lexer.fe`, `src/token.fe`, `src/span.fe`)**:
   One `const fn` scanner core over `[u8; N]` parameterized by `Language` (`Solidity` and `WebIdl`), producing a fixed-capacity `LexOutput<CAP>` (token table, count, and optional located `LexError`). Verified by compile-time (`static_assert`) and run-time (`#[test]`) laws: token spans are non-empty, strictly ordered, non-overlapping, and together with skipped trivia (whitespace and comments) partition `[0, N)`.
2. **Compile-time recursive-descent parsers (`src/solidity.fe`, `src/webidl.fe`, `src/parse_error.fe`)**:
   - **Solidity subset**: `contract` with state variables, function signatures (visibility, mutability, data locations, return types), and bodies (local variables, assignments, `if`/`else if`/`else`, `return`, calls, and precedence-layered expressions via a `BIN_PREC` precedence-climbing table).
   - **Web IDL**: `interface` (with optional inheritance) covering `const`, `readonly` and writable `attribute`, `static` and instance operations, multi-word integer types (`unsigned long long`, `unsigned short`, ...), `Promise<T>`, `sequence<T>`, nullable `?`, and optional parameters with defaults.
3. **Compile-time tables consumed by ordinary Fe (`src/tables.fe`, `src/keccak.fe`, `src/use_tests.fe`)**:
   - Computes real 4-byte Ethereum ABI selectors (`transfer(address,uint256)` -> `0xa9059cbb`, `balanceOf(address)` -> `0x70a08231`, `totalSupply()` -> `0x18160ddd`, `deposit(uint)` -> `0xb6b55f25`) at compile time from a parsed Solidity contract literal and queries the `const` table at run time.
   - Flattens a parsed WebGPU `GPUDevice` Web IDL interface into a `const` getter/setter/operation dispatch table queried at run time.

4. **Typed Web IDL interface (`src/webidl_interface.fe`)**
   Generates a Fe trait from a reduced `GPUDevice` interface using the same parser. The authored `Device` implementation supplies the behavior, and Fe checks calls against the generated signatures.

## Module layout

- `src/span.fe` — `Span`, slice comparisons, and word-packed `ShortName`
- `src/token.fe` — `Language`, `TokenKind`, `Token`, `LexError`, `LexOutput<CAP>`
- `src/lexer.fe` — shared table-driven scanner core and `check_lex_law`
- `src/parse_error.fe` — `ParseError`, `ParseErrorKind`, `TokenCursor`
- `src/solidity.fe` — fixed-capacity Solidity AST and parser
- `src/webidl.fe` — fixed-capacity Web IDL AST and parser
- `src/webidl_interface.fe` — Web IDL trait generator and authored test adapter
- `src/keccak.fe` — pure `const fn` slice Keccak-256 for dynamic-length ABI signatures
- `src/tables.fe` — `SolSelectorTable` and `IdlMethodTable` builders and runtime lookups
- `src/lex_tests.fe`, `src/parse_tests.fe`, `src/use_tests.fe` — compile-time `static_assert` and `#[test]` suites

## How to run

```bash
fe check examples/ctfe-lexer
fe check --backend native examples/ctfe-lexer
fe test examples/ctfe-lexer
fe test --backend native examples/ctfe-lexer
fe fmt --check examples/ctfe-lexer
```

### Typed discovery replies

The discovery example projects the default-argument forms of requestAdapter
and requestDevice. The generated traits distinguish a promise resolving to
a nullable adapter from one resolving to a device. The parser retains
inner nullability separately from the outer marker. Pending<T> is a typed
ticket for a serial discovery session. The compact preview uses the
generated traits and delivers browser promise outcomes through its
device_step export. Outcome 0 means rejection, 1 means a handle and 2
means a resolved null adapter. A null device is invalid. JavaScript
retains the browser objects and awaits promises. The ticket is scoped
to one sequential discovery and does not identify concurrent sessions.

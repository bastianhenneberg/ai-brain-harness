# Contributing

Thanks for your interest in improving the AI Brain Harness.

## Build

```bash
cargo build --workspace
```

The workspace contains the harness CLI (`.`), the tray (`tray/`) and the
shared platform crate (`plattform/`).

## Gates

Every pull request must pass the same checks CI runs:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check
cargo shear
```

## Pull requests

- Keep pull requests **small and focused**: one change, one reason.
- Add or adjust **tests that fail without your change** and pass with it. A
  test that would also pass on the old code proves nothing.
- Explain *why* in the description, not only *what*.
- Do not mix formatting-only changes with behaviour changes.

## Security

Please report vulnerabilities privately — see [SECURITY.md](SECURITY.md).

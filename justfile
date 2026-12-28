packages := "-p xm-core -p xm-ui -p xxmon -p xhw"

default: build

build *args:
    cargo build {{packages}} {{args}}

test *args:
    cargo test {{packages}} {{args}}

check:
    cargo fmt {{packages}} --check
    cargo clippy {{packages}} --all-targets -- -D warnings

run *args:
    cargo run -p xxmon -- {{args}}

cli *args:
    cargo run -p xhw -- {{args}}

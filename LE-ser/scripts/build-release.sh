#!/bin/bash
set -e

echo "=== LCN-Server Release Build ==="

PLATFORM=$(uname -s)
ARCH=$(uname -m)

echo "Platform: $PLATFORM ($ARCH)"

cargo build --release

echo ""
echo "Binary: target/release/lcn-server"
ls -lh target/release/lcn-server

if [ "$PLATFORM" = "Linux" ]; then
    if command -v cargo-deb &> /dev/null; then
        echo ""
        echo "=== Building .deb package ==="
        cargo deb --no-build
        echo "Package: $(ls target/debian/*.deb 2>/dev/null || echo 'N/A')"
    else
        echo ""
        echo "Install cargo-deb for .deb packaging: cargo install cargo-deb"
    fi
fi

echo ""
echo "=== Build complete ==="

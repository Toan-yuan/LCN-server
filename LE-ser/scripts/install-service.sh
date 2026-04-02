#!/bin/bash
set -e

if [ "$(id -u)" -ne 0 ]; then
    echo "Please run with sudo: sudo $0"
    exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(dirname "$SCRIPT_DIR")"
BINARY="$PROJECT_DIR/target/release/lcn-server"
SERVICE_FILE="$PROJECT_DIR/lcn-server.service"

if [ ! -f "$BINARY" ]; then
    echo "Error: Binary not found at $BINARY"
    echo "Run 'cargo build --release' first."
    exit 1
fi

echo "Installing lcn-server systemd service..."

cp "$SERVICE_FILE" /etc/systemd/system/lcn-server.service
systemctl daemon-reload
systemctl enable lcn-server.service
systemctl start lcn-server.service

echo ""
echo "Service installed and started!"
echo "Check status: sudo systemctl status lcn-server"
echo "View logs:    sudo journalctl -u lcn-server -f"
echo "Stop:         sudo systemctl stop lcn-server"
echo "Disable:      sudo systemctl disable lcn-server"

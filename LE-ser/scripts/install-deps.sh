#!/bin/bash
set -e

if [ "$(id -u)" -ne 0 ]; then
    echo "Please run with sudo: sudo $0"
    exit 1
fi

echo "Installing LCN-Server build dependencies..."

apt-get update
apt-get install -y \
    build-essential \
    pkg-config \
    libxdo-dev \
    libxcb-shm0-dev \
    libxcb-randr0-dev \
    libxcb-render0-dev \
    libxcb-shape0-dev \
    libxcb-xfixes0-dev \
    libxcb1-dev \
    libx11-dev \
    libxkbcommon-dev \
    libxkbcommon-x11-dev \
    libwayland-dev \
    libgl-dev \
    libfontconfig-dev \
    libfreetype-dev

echo "All build dependencies installed successfully!"

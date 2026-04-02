# LCN Remote Desktop

局域网远程桌面系统 — 跨平台 Linux 主机远程控制解决方案

## 概述

LCN（LAN Control Network）是一套基于自定义 LCNP 二进制协议的远程桌面系统，由 **Linux 服务端**和 **Windows 客户端**组成，专为局域网内远程控制 Linux 主机而设计。

全部通信通过 TLS 加密传输，支持 HMAC-SHA256 密码认证、UDP 组播设备自动发现、屏幕实时推流、键鼠远程控制、双向剪贴板同步和双向文件传输。

## 项目结构

```
LCN-solo/
├── LE-ser/          # Linux 服务端（被控端）
│   └── src/
│       ├── app/     # 应用逻辑（主机服务、屏幕捕获、编码）
│       ├── core/    # 核心模块（输入注入、剪贴板、文件传输）
│       └── net/     # 网络层（LCNP 协议、TLS 传输、设备发现）
├── win-cos/         # Windows 客户端（控制端）
│   └── src/
│       ├── app/     # 应用逻辑（连接管理、会话状态）
│       ├── core/    # 核心模块（解码、剪贴板、文件传输）
│       ├── net/     # 网络层（LCNP 协议、TLS 传输、设备发现）
│       └── ui/      # 图形界面（eframe/egui）
└── README.md
```

## 功能特性

| 功能 | 说明 |
|------|------|
| 屏幕推流 | 服务端捕获屏幕并以 JPEG 编码推送，支持自适应质量调节 |
| 分辨率控制 | 客户端可选最大传输分辨率（1080p / 2K / 4K），服务端自动缩放 |
| 键鼠控制 | 完整键盘（含修饰键和 Unicode）和鼠标（含滚轮）远程输入 |
| 剪贴板同步 | 双向剪贴板文本同步 |
| 文件传输 | 双向文件传输（客户端→服务端 / 服务端→客户端） |
| 设备发现 | UDP 组播自动发现同一局域网内的设备 |
| 全屏模式 | F11 切换全屏，浮窗退出按钮 |
| 连接历史 | 自动记录连接历史，支持一键重连 |
| TLS 加密 | 全部通信通过 TLS 加密，支持 TOFU 证书指纹校验 |
| 密码认证 | HMAC-SHA256 挑战-应答认证机制 |
| 多显示器 | 支持服务端多显示器切换 |

## 网络架构

```
┌──────────────────┐          TLS/TCP          ┌──────────────────┐
│   Windows 客户端  │ ◄══════════════════════► │   Linux 服务端    │
│   (win-cos)       │       Port 17520         │   (LE-ser)       │
│                   │                          │                   │
│  ┌─────────────┐  │      UDP Multicast       │  ┌─────────────┐ │
│  │ 设备发现     │ ◄─────────────────────────► │  │ 设备广播     │ │
│  └─────────────┘  │    239.255.17.52:17521   │  └─────────────┘ │
└──────────────────┘                           └──────────────────┘
```

## 快速开始

### 服务端（Linux）

```bash
# 安装依赖（Ubuntu/Debian）
sudo apt install build-essential pkg-config libx11-dev libxcb1-dev libxdo-dev

# 编译
cd LE-ser
cargo build --release

# 启动（设置密码）
./target/release/lcn-server --port 17520 --password your_password
```

### 客户端（Windows）

```bash
# 编译
cd win-cos
cargo build --release

# 运行
.\target\release\lcn-viewer.exe
```

客户端启动后：
1. 在"Discovered Devices"列表中点击已发现的设备
2. 或在"Quick Connect"中手动输入 IP、端口和密码
3. 连接成功后自动打开远程桌面查看器

## LCNP 协议

LCN Protocol (LCNP) 是专为远程桌面设计的二进制协议：

- **头部**：16 字节固定头（magic 3B + version 1B + type 1B + reserved 1B + flags 2B + seq 4B + payload_len 4B）
- **消息类型**：握手(0x01)、认证(0x02/0x05)、会话控制(0x03)、能力协商(0x04)、视频帧(0x10)、输入事件(0x20)、剪贴板(0x30)、文件传输(0x40-0x42)、心跳(0xF0)、断开(0xFF)
- **安全**：所有数据通过 TLS 1.2/1.3 加密传输
- **认证**：HMAC-SHA256 挑战-应答机制

## 端口说明

| 端口 | 协议 | 用途 |
|------|------|------|
| 17520 (可配置) | TCP | LCNP 会话通道（TLS 加密） |
| 17521 | UDP | 组播设备发现 |

## 技术栈

### 服务端 (LE-ser)
- **Rust** + **Tokio** 异步运行时
- **scrap** — 屏幕捕获
- **jpeg-encoder** — JPEG 编码
- **enigo** — 键鼠输入注入
- **rustls** — TLS 实现
- **arboard** — 剪贴板操作

### 客户端 (win-cos)
- **Rust** + **Tokio** 异步运行时
- **eframe/egui** — 原生 GUI 框架
- **zune-jpeg** — 高性能 JPEG 解码
- **rustls** — TLS 实现（TOFU 证书校验）
- **arboard** — 剪贴板操作

## 防火墙配置

### Linux 服务端（UFW）
```bash
sudo ufw allow 17520/tcp
sudo ufw allow 17521/udp
```

### Windows 客户端
确保防火墙允许 lcn-viewer.exe 的出站连接。

## 许可证

MIT License

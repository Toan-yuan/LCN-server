# LCN-Server

LAN 远程桌面 —— Linux 主机服务端

## 简介

LCN-Server 是 LCN 远程桌面系统的 **Linux 服务端**组件，运行在被控制的 Linux 主机上，提供屏幕画面采集与推送、远程键鼠输入注入、剪贴板同步等功能。与 Windows 端的 LCN-Viewer 配合使用。

## 功能

- 屏幕采集与实时推送（基于 scrap）
- 远程键盘/鼠标输入注入（基于 enigo）
- LCNP 自定义二进制协议通信
- UDP 组播设备自动发现（239.255.17.52:17521）
- 连接密码认证
- 剪贴板同步
- 多显示器支持
- JSON 配置文件持久化

## 网络端口

| 端口 | 协议 | 用途 |
|------|------|------|
| 17520 (默认，可配置) | TCP | LCNP 会话通道 |
| 17521 | UDP | 组播设备发现 |

## 构建

### 安装依赖（Ubuntu/Debian）

```bash
sudo ./scripts/install-deps.sh
```

### 编译

```bash
cargo build --release
```

### 构建 .deb 包

```bash
cargo install cargo-deb
cargo deb
```

## 使用

### 基本启动

```bash
./target/release/lcn-server
```

### 带参数启动

```bash
lcn-server --port 17520 --password mypass --fps 30 --monitor 0 --name "My-Linux-PC"
```

### 命令行参数

| 参数 | 说明 | 默认值 |
|------|------|--------|
| `--port <PORT>` | 监听端口 | 17520 |
| `--password <PASS>` | 连接密码 | 无 |
| `--fps <FPS>` | 采集帧率 | 30 |
| `--monitor <INDEX>` | 显示器索引 | 0 |
| `--name <NAME>` | 设备名称 | 主机名 |

### 配置文件

配置保存在 `~/.config/lcn-server/config.json`，首次运行自动创建。

## 防火墙

如果使用 UFW：

```bash
sudo ufw allow 17520/tcp
sudo ufw allow 17521/udp
```

## 技术栈

- Rust + Tokio 异步运行时
- scrap — 屏幕采集
- enigo — 输入注入
- arboard — 剪贴板操作
- LCNP — 自定义二进制协议

## 许可证

MIT License

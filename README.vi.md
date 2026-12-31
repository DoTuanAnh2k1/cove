<div align="center">

<img src="shuttle-app/static/fedchat-logo.svg" width="96" alt="Logo Fedchat">

# Fedchat

**Mọi app nhắn tin gom vào một cửa sổ nhỏ.**

[![CI](https://github.com/DoTuanAnh2k1/fedchat/actions/workflows/ci.yml/badge.svg)](https://github.com/DoTuanAnh2k1/fedchat/actions/workflows/ci.yml) [![License: AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue)](LICENSE)

[English](README.md) | Tiếng Việt

</div>

> Bạn có bao giờ mệt vì phải nhảy qua nhảy lại giữa đủ thứ app nhắn tin trong lúc đang "làm việc" không?
> Đây là giải pháp.

![Fedchat: một danh sách chat cho sáu app, một nhóm chat, và ô tìm kiếm chung cho tất cả](docs/images/fedchat.png)

Messenger, WhatsApp, Telegram, Zalo, Instagram và WorkAI nằm chung một danh sách bên trái màn hình. Bấm `Ctrl+Space`, trả lời, bấm lần nữa là xong. Fedchat là viết tắt của **Federation chat**.

- **Một hộp thư chung:** lọc theo app, ghim đoạn chat, tìm một lần ra hết.
- **Nhắn tin đầy đủ:** ảnh, video, file, tin nhắn thoại, trả lời, thả cảm xúc, chuyển tiếp giữa các app.
- **Giao diện của bạn:** lấy theme từ Messenger, Instagram và Telegram, tự đặt thêm nền và biệt danh.
- **Nhẹ:** khoảng 350 MB RAM cho cả sáu app khi đang ẩn, đo trên một laptop Ubuntu.

![Fedchat: đoạn chat có màu riêng, menu của đoạn chat và phần cài đặt](docs/images/fedchat-more.png)

## Cài nhanh

Tải file cho máy của bạn ở trang [Releases](https://github.com/DoTuanAnh2k1/fedchat/releases).

**Linux** (Ubuntu 24.04 trở lên, GNOME)

```bash
sudo apt install libwebkit2gtk-4.1-0 libayatana-appindicator3-1 libxdo3 gnome-keyring python3 ffmpeg
mkdir -p ~/.local/opt/fedchat
tar xzf fedchat-*-linux-x86_64.tar.gz -C ~/.local/opt/fedchat --strip-components=1
~/.local/opt/fedchat/hop-thu
```

**macOS** 13 trở lên, chip Apple (bản thử): mở file `.dmg` rồi kéo Fedchat vào Applications. Lần đầu, cho phép app ở **System Settings → Privacy & Security → Open Anyway**.

**Windows** (bản thử): chạy file `-setup.exe`. Nếu Windows cảnh báo, chọn **More info → Run anyway**.

Có cảnh báo là vì các bản này chưa được ký. Bản macOS và Windows chưa được dùng với tài khoản thật.

Sau đó thêm tài khoản ở **Settings → Accounts**. Riêng Telegram cần API id và hash của bạn, lấy miễn phí ở [my.telegram.org](https://my.telegram.org).

## Phím tắt

| Phím | Tác dụng |
| --- | --- |
| `Ctrl+Space` (macOS: `Option+Space`) | Hiện hoặc ẩn cửa sổ |
| `1` đến `9` | Mở đoạn chat đó (đang gõ chữ thì bấm `Alt` + số) |
| `Ctrl+1` đến `Ctrl+9` | Xem tất cả app, hoặc riêng một app |
| `Esc` | Quay lại |

## Tin nhắn của bạn

Máy bạn nói chuyện thẳng với từng mạng, Fedchat không có máy chủ. Tin nhắn và phiên đăng nhập được mã hóa trên ổ đĩa, nhưng **ảnh và file đã tải về thì chưa**, và app chưa có khóa riêng. Chi tiết ở [SECURITY.md](SECURITY.md#how-your-messages-are-protected) (tiếng Anh).

> [!WARNING]
> Phần lớn các mạng này không chính thức hỗ trợ kiểu app như vậy và **có thể hạn chế hoặc khóa tài khoản của bạn**. Đừng bắt đầu bằng tài khoản mà bạn không thể để mất. Fedchat không liên kết với mạng nào trong số đó.

## Đóng góp

Xem [CONTRIBUTING.md](CONTRIBUTING.md) (tiếng Anh).

## Nguồn gốc và giấy phép

Ý tưởng đến từ [Shuttle](https://github.com/smsheese/shuttle) của Mohammed Sheese Sheikh. Fedchat phát triển tiếp từ mã nguồn mở của Shuttle, biến ý tưởng đó thành một cửa sổ nhỏ để dùng hằng ngày. Cảm ơn [tất cả những người có phần mềm được dùng ở đây](ATTRIBUTION.md).

© 2026 [DoTuanAnh2k1](https://github.com/DoTuanAnh2k1) và những người đóng góp cho Fedchat, © 2026 Mohammed Sheese Sheikh và những người đóng góp cho Shuttle. Phần mềm tự do theo giấy phép [GNU AGPL-3.0-or-later](LICENSE).

<div align="center">

<img src="shuttle-app/static/fedchat-logo.svg" width="96" alt="Logo Fedchat">

# Fedchat

**Mọi app nhắn tin gom vào một cửa sổ nhỏ. Bấm Ctrl+Space, trả lời, bấm lần nữa là xong.**

[![CI](https://github.com/DoTuanAnh2k1/fedchat/actions/workflows/ci.yml/badge.svg)](https://github.com/DoTuanAnh2k1/fedchat/actions/workflows/ci.yml) [![License: AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue)](LICENSE)

[English](README.md) | Tiếng Việt

</div>

> Bạn có bao giờ mệt vì phải nhảy qua nhảy lại giữa đủ thứ app nhắn tin trong lúc đang "làm việc" không?
> Đây là giải pháp.

![Fedchat: một danh sách chat cho sáu app, một nhóm chat, và ô tìm kiếm chung cho tất cả](docs/images/fedchat.png)

Messenger, WhatsApp, Telegram, Zalo, Instagram và WorkAI nằm chung một danh sách. Cửa sổ hiện ra bên trái màn hình, nằm trên các cửa sổ khác, và ẩn đi khi bạn xong việc. Người và tin nhắn trong ảnh đều là dữ liệu mẫu.

Fedchat là viết tắt của **Federation chat**: nhiều mạng riêng, trò chuyện ở một chỗ.

## Làm được gì

- **Một hộp thư chung.** Chat của cả sáu app trong một danh sách. Lọc theo app, ghim đoạn chat quan trọng, tìm một lần ra hết mọi app.
- **Dùng bằng bàn phím.** Mở, trả lời, ẩn đi mà không cần chạm chuột.
- **Nhắn tin đầy đủ.** Chữ, nhiều ảnh một lúc, video, file, tin nhắn thoại, trả lời, thả cảm xúc, chuyển tiếp từ app này sang app khác. Mỗi app hỗ trợ hơi khác nhau một chút.
- **Đọc được chat mã hóa đầu cuối của Messenger**, kể cả tin cũ sau khi bạn nhập mã PIN Messenger.
- **Giữ nguyên giao diện quen thuộc.** Lấy theme từ Messenger, Instagram và Telegram; đoạn chat nào cũng đặt được nền và biệt danh riêng.
- **Không làm phiền.** Tắt thông báo từng đoạn chat, từng app hoặc tất cả. Cửa sổ đang mở thì không bật thông báo nữa. App không báo "đã xem" cho đến khi bạn tự bật.

![Fedchat: đoạn chat có màu riêng, menu của đoạn chat và phần cài đặt](docs/images/fedchat-more.png)

## Phím tắt

| Phím | Tác dụng |
| --- | --- |
| `Ctrl+Space` | Hiện hoặc ẩn cửa sổ, ở bất cứ đâu |
| `1` đến `9` | Mở đoạn chat có số đó trong danh sách |
| `Alt+1` đến `Alt+9` | Như trên, dùng khi đang gõ chữ |
| `Ctrl+1` | Xem tất cả app |
| `Ctrl+2` đến `Ctrl+9` | Xem riêng một app |
| `Ctrl+V` | Đính kèm ảnh hoặc file vừa copy |
| `Esc` | Quay lại |

## Phần nào của Shuttle, phần nào làm mới

**Bạn chỉ cài một app là Fedchat.** Shuttle không phải dịch vụ mà Fedchat đăng nhập vào, và bạn không cần cài nó. Fedchat bắt đầu từ mã nguồn của [Shuttle](https://github.com/smsheese/shuttle), một app chat mã nguồn mở của Mohammed Sheese Sheikh, rồi được sửa tiếp từ đó.

| Phần | Có sẵn từ Shuttle | Làm mới hoặc viết lại trong Fedchat |
| --- | --- | --- |
| Ứng dụng | Hộp thư chung, tìm kiếm, lưu trữ mã hóa, thông báo, chuyển tiếp | Cửa sổ bên trái màn hình bật tắt bằng `Ctrl+Space`, phím số, lọc theo app, giao diện mới |
| WhatsApp | Phần kết nối | Giữ nguyên |
| Telegram | Phần kết nối | Gửi ảnh, video, file; theme; không lưu ảnh và video xem một lần |
| Messenger, Instagram | Kết nối kiểu cũ, phải gõ mật khẩu vào app | **Viết lại**: đăng nhập trên trang của chính mạng đó, nhận tin tức thời, theme, và chat mã hóa trên Messenger |
| Zalo, WorkAI | Không có | **Làm mới** |
| Signal, email | Phần kết nối | Giữ nguyên, chưa thử trong Fedchat |

**Cách kết nối:** mỗi mạng có một chương trình nhỏ riêng chạy trên máy bạn và nói chuyện thẳng với mạng đó. Không tin nhắn nào đi qua máy chủ của Shuttle hay Fedchat. Fedchat chỉ liên hệ máy chủ của Shuttle để tải chương trình phụ cho một số mạng như WhatsApp và Telegram.

## Cài đặt

Fedchat được làm và dùng hằng ngày trên **Ubuntu với GNOME** (Wayland). Các bản Linux khác chắc cũng chạy được, nhưng bạn phải tự gán phím tắt cho lệnh `hop-thu --toggle`. Có cả bản thử cho **macOS** và **Windows**: mở lên được, nhưng chưa ai dùng với tài khoản thật, và chưa được ký nên hệ thống sẽ cảnh báo trước khi mở.

**1. Tải app**

Tải file `.tar.gz` và `SHA256SUMS` ở [bản phát hành mới nhất](https://github.com/DoTuanAnh2k1/fedchat/releases/latest). Bản này dành cho máy Intel hoặc AMD 64-bit chạy Ubuntu 24.04 trở lên. Nếu chưa có bản phát hành nào, bạn tự build theo hướng dẫn bên dưới. Mở terminal ở thư mục vừa tải về:

```bash
sudo apt install libwebkit2gtk-4.1-0 libayatana-appindicator3-1 libxdo3 gnome-keyring python3 ffmpeg
sha256sum -c SHA256SUMS
mkdir -p ~/.local/opt/fedchat
tar xzf fedchat-*-linux-x86_64.tar.gz -C ~/.local/opt/fedchat --strip-components=1
```

<details>
<summary>Hoặc tự build</summary>

```bash
sudo apt install git build-essential pkg-config perl python3 ffmpeg \
  libgtk-3-dev libwebkit2gtk-4.1-dev libjavascriptcoregtk-4.1-dev libsoup-3.0-dev \
  librsvg2-dev libdbus-1-dev libssl-dev libayatana-appindicator3-dev libxdo-dev \
  gnome-keyring libsecret-1-0
```

Cần thêm [Rust](https://rustup.rs), [Node.js](https://nodejs.org) 20 trở lên và [Go](https://go.dev/dl/) 1.26 trở lên.

```bash
git clone https://github.com/DoTuanAnh2k1/fedchat.git
cd fedchat
./scripts/build-linux.sh ~/.local/opt/fedchat
```

</details>

**2. Chạy**

```bash
~/.local/opt/fedchat/hop-thu
```

Lần chạy đầu, Fedchat tự thêm mình vào menu ứng dụng, đặt phím `Ctrl+Space` và tự chạy ẩn mỗi khi bạn đăng nhập máy. Hai mục sau đổi được trong **Settings → Keyboard**. Để cả bốn chương trình chung một thư mục, vì mỗi chương trình còn lại phụ trách một mạng.

**3. Thêm tài khoản** trong **Settings → Accounts → Add account**

| App | Cách đăng nhập |
| --- | --- |
| Messenger, Instagram, WorkAI | Trên chính trang đăng nhập của mạng đó |
| WhatsApp, Zalo | Quét mã QR bằng điện thoại |
| Telegram | Quét mã QR, hoặc số điện thoại và mã xác nhận. Trước đó cần lấy API id và hash miễn phí của riêng bạn tại [my.telegram.org](https://my.telegram.org) |

WhatsApp và Telegram cần thêm một chương trình phụ. Fedchat tải về lúc bạn thêm tài khoản, từ máy chủ của dự án Shuttle, và đối chiếu mã SHA-256.

**Cập nhật:** làm lại bước 1, rồi thoát và mở lại Fedchat. **Settings → About** sẽ báo khi có bản mới. **Gỡ:** xóa `~/.local/opt/fedchat` và `~/.local/share/shuttle`. Thư mục thứ hai chứa tin nhắn và phiên đăng nhập của bạn.

## Tốn bao nhiêu tài nguyên

Đo trên một laptop chạy Ubuntu 25.10, đang nối đủ sáu tài khoản (RAM tính theo PSS, tức phần bộ nhớ dùng chung chỉ tính một lần):

| | RAM | CPU, tính trên một nhân |
| --- | --- | --- |
| Fedchat, đã ẩn một lúc | **khoảng 350 MB** | chưa đo |
| Fedchat, giao diện đang nạp | khoảng 550 đến 690 MB | 0,3 đến 0,9 % |
| Chrome, 15 tiến trình, để so sánh | khoảng 1150 MB | chưa đo |

Sau mười phút không dùng tới, phần giao diện tự trả lại bộ nhớ. Mở lại mất khoảng một giây, trong lúc đó tin nhắn vẫn về bình thường. App chiếm khoảng 120 MB ổ cứng, chưa tính tin nhắn và ảnh của bạn.

Đây là số đo từng lần, không phải bài so sánh chuẩn. Số của Chrome là một phiên lướt web bình thường, chỉ để dễ hình dung.

## Tin nhắn của bạn có an toàn không

Fedchat không có máy chủ, cũng không có tài khoản riêng. Máy bạn nói chuyện thẳng với từng mạng.

**Được bảo vệ**

- Tin nhắn, danh bạ và danh sách chat nằm trong cơ sở dữ liệu mã hóa (SQLCipher, AES-256). Phiên đăng nhập cũng được mã hóa.
- Khóa nằm trong kho khóa của hệ thống, không để cạnh dữ liệu. Chỉ khi máy không có kho khóa thì nó mới nằm trong một file mà riêng người dùng của bạn đọc được.
- Thư mục dữ liệu chỉ người dùng của bạn mở được.
- Chương trình phụ của WhatsApp chỉ nghe trong máy và từ chối yêu cầu không có mật khẩu.
- Thống kê sử dụng và báo lỗi đều tắt, Fedchat cũng không có khóa để gửi đi. App chỉ hỏi GitHub vài giờ một lần xem có bản mới không.
- Ảnh và video xem một lần của Messenger, Instagram, WhatsApp và Telegram không được hiện hay lưu lại. Fedchat nhắc bạn mở trên điện thoại.

**Chưa được bảo vệ, bạn nên biết**

- **Ảnh, video, file, ảnh đại diện và bản xem trước link đã tải về thì không mã hóa**, cùng với một số mã đoạn chat, mốc thời gian và log của chương trình phụ WhatsApp. Nếu người khác có thể chạm vào ổ cứng, hãy bật mã hóa toàn bộ ổ đĩa.
- Chưa có khóa ứng dụng. Ai dùng máy lúc bạn chưa khóa màn hình đều đọc được chat, và mọi chương trình chạy dưới quyền của bạn cũng vậy.
- Xem trước link đang bật sẵn. Khi tin nhắn có link hiện ra, máy bạn sẽ truy cập trang đó và trang đó thấy địa chỉ IP của bạn. Tắt trong **Settings → Privacy**.
- Mã hóa giữa người với người là chuyện của từng mạng. Chat WhatsApp và chat Messenger mã hóa vẫn là mã hóa đầu cuối, Fedchat chỉ là một thiết bị của bạn. Chat Telegram thường, Instagram, Zalo và WorkAI thì công ty vận hành đọc được, dù bạn có dùng Fedchat hay không.
- Chưa có bên độc lập nào kiểm tra mã nguồn này.

Chi tiết hơn (tiếng Anh): [docs/storage.md](docs/storage.md), [PRIVACY.md](PRIVACY.md), [SECURITY.md](SECURITY.md).

> [!WARNING]
> Trừ Telegram dùng thư viện chính thức, Fedchat kết nối các mạng theo cách mà họ không chính thức hỗ trợ. **Tài khoản có thể bị hạn chế hoặc khóa.** Đừng thử với tài khoản mà bạn không thể mất. Fedchat không liên quan tới Meta, WhatsApp, Telegram, Zalo hay WorkAI. Với tài khoản công ty, hãy hỏi xem công ty có cho phép không.

## Dành cho lập trình viên

Rất hoan nghênh bạn đóng góp: [CONTRIBUTING.md](CONTRIBUTING.md) (tiếng Anh) hướng dẫn cách cài, chạy test và gửi thay đổi.

App viết bằng Rust ([Tauri 2](https://tauri.app)), giao diện [Svelte 5](https://svelte.dev). Mỗi mạng là một chương trình nhỏ riêng (Go hoặc Python) trao đổi với app bằng từng dòng JSON, nên một cái hỏng không kéo theo cái khác.

```bash
cd shuttle-app && npm ci && npm run dev    # giao diện với chat mẫu, xem trong trình duyệt
npm test && npm run check                  # test giao diện
cd src-tauri && cargo test                 # test app
python3 -m unittest discover -s connectors/tests    # chạy ở thư mục gốc: các kết nối Python
```

Nên đọc [docs/overview.md](docs/overview.md) trước. Nhiều tài liệu, thư mục và tên file vẫn mang tên Shuttle.

## Nguồn gốc và giấy phép

Fedchat là bản sửa đổi từ **[Shuttle](https://github.com/smsheese/shuttle)** của Mohammed Sheese Sheikh, nền tảng của toàn bộ dự án này. Đây là dự án riêng, không phải bản Shuttle chính thức. Việc kết nối tới các mạng dùng [mautrix-meta](https://github.com/mautrix/meta), [GOWA](https://github.com/aldinokemal/go-whatsapp-web-multidevice), [TDLib](https://github.com/tdlib/td) và [zca-go](https://github.com/panoti/zca-go); danh sách đầy đủ ở [ATTRIBUTION.md](ATTRIBUTION.md).

Bản quyền © 2026 [DoTuanAnh2k1](https://github.com/DoTuanAnh2k1) và những người đóng góp cho Fedchat.<br>
Bản quyền © 2026 Mohammed Sheese Sheikh và những người đóng góp cho Shuttle.

Phần mềm tự do theo giấy phép [GNU AGPL-3.0-or-later](LICENSE), không kèm bảo hành. Nếu bạn chia sẻ bản đã sửa, hãy chia sẻ cả mã nguồn.

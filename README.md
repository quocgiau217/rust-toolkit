# rust-toolkit

Năm công cụ Rust nhỏ, tập trung vào hiệu năng, gói trong một Cargo workspace.
Mỗi công cụ là một binary crate riêng, dùng chung crate `common`.

| Crate | Công cụ | Mô tả |
|-------|---------|-------|
| `minigrep` | Tìm text | Tìm theo regex đệ quy trong thư mục, tô màu, số dòng |
| `squeeze` | Nén/giải nén | Thuật toán Huffman tự viết, round-trip chính xác |
| `webserver` | REST API | Axum + SQLite, CRUD cho `tasks` |
| `loganalyzer` | Phân tích log | Đọc stream log lớn, thống kê nhanh, top-N |
| `imgcli` | Xử lý ảnh | Resize/crop/chỉnh sáng-tương phản/xoay-lật/tăng độ nét hàng loạt (song song với rayon) |

## Dashboard web (cả 5 công cụ trong trình duyệt)
```bash
cargo run --release -p webserver
```
Rồi mở http://127.0.0.1:3000. Có 5 tab: Tìm kiếm, Nén file, Phân tích log, Xử lý ảnh, Công việc.
Cổng 3000 đang bận thì server báo rõ và gợi ý lệnh; chọn cổng khác bằng biến `PORT`:
```powershell
$env:PORT="3001"; cargo run --release -p webserver
```
Dashboard có bố cục nhập liệu / kết quả, hướng dẫn từng công cụ và nút chuyển giao diện hệ thống / sáng / tối (ghi nhớ trên trình duyệt).
Tác vụ tìm kiếm, nén, phân tích log và xử lý ảnh hiển thị tiến trình tải lên, có thể hủy; ảnh xử lý xong tải từng file hoặc đóng gói ZIP. Tìm kiếm hỗ trợ glob bao gồm/loại trừ và tối đa 5 dòng ngữ cảnh mỗi phía. Log được ghi vào file tạm rồi phân tích theo luồng thay vì giữ toàn bộ nội dung trong RAM.
Xử lý ảnh có preset, so sánh trước/sau, xuất PNG/JPEG/WebP, cùng phân tích gợi ý ảnh thiếu sáng/mờ, giảm nhiễu nhẹ, cân bằng trắng và tự chuẩn hóa hướng JPEG theo EXIF. Đầu ra mặc định bỏ metadata; có thể giữ EXIF khi xuất JPEG. “Tăng độ nét” chỉ làm rõ cạnh nhẹ, không khôi phục chi tiết đã mất hay sửa rung nặng.

Tìm kiếm có thể chạy trực tiếp bằng regex hoặc dùng chỉ mục nền (văn bản, gần đúng, ký hiệu Rust/khóa JSON). Chỉ mục quét lại mỗi 2 giây, chỉ đọc file thay đổi, giới hạn 256 MiB/100.000 file mỗi dự án và tối đa hai dự án cùng lúc; bỏ file đơn lẻ trên 4 MiB cùng `.git`, `target`, `node_modules`, `vendor`, `dist`. Mặc định chỉ gồm mã/tài liệu thông dụng. Chọn thư mục dự án, nhấn “Tạo / cập nhật chỉ mục”, rồi chọn chế độ chỉ mục.

Máy chủ chỉ lắng nghe `127.0.0.1`; đây là công cụ cục bộ, chưa có đăng nhập. Không đổi bind address và không đưa cổng này ra mạng LAN/Internet hoặc đặt sau reverse proxy công khai. Muốn triển khai nhiều người dùng cần thiết kế xác thực, giới hạn tốc độ/kích thước request, kiểm soát đường dẫn, bảo vệ CSRF và cấu hình TLS trước.

Có thể bật lớp bảo vệ chuẩn bị sẵn cho môi trường nội bộ bằng biến `TOOLKIT_TOKEN` (ít nhất 32 ký tự) và `TOOLKIT_ROOT` (thư mục gốc được phép tìm kiếm). Giao diện có ô nhập khóa theo phiên trình duyệt; server vẫn chỉ bind loopback, giới hạn 120 request/phút và tối đa 4 tác vụ song song. Đây là lớp bảo vệ bổ sung, chưa thay thế hệ thống đăng nhập/phân quyền nhiều người dùng.

Khi chỉnh giao diện, có thể xem file đã lưu mà không build lại Rust (cần Node.js 18+ và backend đang chạy):
```powershell
node scripts/preview-ui.cjs http://127.0.0.1:3000
```
Mở http://127.0.0.1:4173; tải lại trang sau khi lưu HTML/CSS/JS. Đổi cổng xem trước bằng `UI_PREVIEW_PORT`.

Tab Nén xử lý theo luồng qua file tạm: nhận file tới 4 GiB mà RAM server gần như không đổi.
Nên dùng `--release`: các phần xử lý nặng (regex, Huffman, resize ảnh) nhanh hơn bản debug khoảng 10 lần.

## Demo CLI
```bash
powershell -ExecutionPolicy Bypass -File scripts\demo.ps1
```
Server demo chạy trên một cổng trống riêng, không đụng tới dashboard đang mở ở cổng 3000, và tự tắt khi script kết thúc.
Thêm `-KeepServer` nếu muốn giữ nó chạy tiếp.

Benchmark nhanh cho Huffman (tạo dữ liệu ngẫu nhiên tạm, đo nén/giải nén bản release và xác minh round-trip):
```powershell
powershell -ExecutionPolicy Bypass -File scripts\benchmark.ps1
```

## Yêu cầu
- Rust stable (cài qua https://rustup.rs). Máy này dùng host `x86_64-pc-windows-gnu`.
- **mingw-w64 trên PATH** (cung cấp `as.exe`, `dlltool.exe`, `gcc.exe`). Trên toolchain GNU, mọi crate đều cần nó
  (`clap`/`walkdir` kéo theo `windows-sys`), và `webserver` cần thêm `gcc` để biên dịch SQLite.
  ```bash
  export PATH="/c/duong/dan/toi/mingw64/bin:$PATH"
  ```

## Build & test
```bash
cargo build                                        # build cả workspace
cargo test --workspace                             # toàn bộ unit, CLI, API và doc tests
cargo clippy --all-targets -- -D warnings          # lint
cargo build --release                              # bản tối ưu (nhanh hơn nhiều khi đo hiệu năng)
```

## Cách dùng từng công cụ
```bash
# 1) minigrep — tìm "TODO" trong thư mục src, không phân biệt hoa thường
cargo run -p minigrep -- -i "TODO" src/
#    -c đếm, -l chỉ in tên file, -v đảo ngược, -N ẩn số dòng, --hidden gồm file ẩn
#    exit code: 0 = có kết quả, 1 = không có, 2 = lỗi (giống grep)

# 2) squeeze — nén rồi giải nén
cargo run -p squeeze -- compress big.txt -o big.huf
cargo run -p squeeze -- decompress big.huf -o out.txt
#    nén theo luồng (đọc file 2 lượt), RAM gần như cố định, nên file lớn hơn RAM vẫn nén được

# 3) webserver — chạy API ở http://127.0.0.1:3000
cargo run -p webserver
#   curl -X POST localhost:3000/tasks -H 'content-type: application/json' -d '{"title":"learn Rust"}'
#   curl localhost:3000/tasks
#   curl -X PUT localhost:3000/tasks/1 -H 'content-type: application/json' -d '{"done":true}'
#   curl -X DELETE localhost:3000/tasks/1
#   DB mặc định là ./tasks.db; đổi bằng DATABASE_URL=sqlite://C:/duong/dan/tasks.db (dùng đường dẫn kiểu Windows).
#   Mẹo Windows: curl trong Git Bash làm hỏng tiếng Việt khi truyền thẳng trên dòng lệnh.
#   Hãy ghi body ra file UTF-8 rồi gửi bằng --data-binary @body.json (server lưu UTF-8 đúng).

# 4) loganalyzer — thống kê file log
cargo run -p loganalyzer -- access.log --top 10
cargo run -p loganalyzer -- access.log --json
#    RAM có giới hạn kể cả khi log có hàng triệu IP/đường dẫn khác nhau: đếm chính xác tới --max-keys (mặc định 100000),
#    vượt ngưỡng thì top-N thành ước lượng và báo kèm sai số tối đa

# 5) imgcli — resize (giữ tỉ lệ) + grayscale hàng loạt ảnh trong ./photos ra ./out, chạy song song
cargo run -p imgcli -- --width 800 --grayscale ./photos -o ./out
#    thao tác áp theo thứ tự: resize → crop → grayscale → brightness → contrast → rotate/flip → sharpen
#    thêm: --contrast -100..100 --rotate 90|180|270 --flip-horizontal --flip-vertical
#    --recursive để duyệt thư mục con; file hỏng chỉ báo lỗi, không dừng cả lô
#    với -o, cấu trúc thư mục con được giữ nguyên (photos/2024/a.png -> out/2024/a.png), không ghi đè file trùng tên
#    không có -o: ghi cạnh ảnh gốc thành *_out.*; chạy lại sẽ không xử lý lại các file *_out đó
#    --sharpen áp dụng unsharp mask nhẹ để làm rõ cạnh; không phải khử mờ/nâng cấp ảnh AI
```

Chi tiết thiết kế xem `docs/SPEC.md`; kế hoạch xem `docs/PLAN.md`.

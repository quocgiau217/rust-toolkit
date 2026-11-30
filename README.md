# rust-toolkit

Năm công cụ Rust nhỏ, tập trung vào hiệu năng, gói trong một Cargo workspace.
Mỗi công cụ là một binary crate riêng, dùng chung crate `common`.

| Crate | Công cụ | Mô tả |
|-------|---------|-------|
| `minigrep` | Tìm text | Tìm theo regex đệ quy trong thư mục, tô màu, số dòng |
| `squeeze` | Nén/giải nén | Thuật toán Huffman tự viết, round-trip chính xác |
| `webserver` | REST API | Axum + SQLite, CRUD cho `tasks` |
| `loganalyzer` | Phân tích log | Đọc stream log lớn, thống kê nhanh, top-N |
| `imgcli` | Xử lý ảnh | Resize/crop/grayscale/brightness hàng loạt (song song với rayon) |

## Dashboard web (cả 5 công cụ trong trình duyệt)
```bash
cargo run --release -p webserver
```
Rồi mở http://127.0.0.1:3000. Có 5 tab: Tìm kiếm, Nén file, Phân tích log, Xử lý ảnh, Công việc.
Cổng 3000 đang bận thì server báo rõ và gợi ý lệnh; chọn cổng khác bằng biến `PORT`:
```powershell
$env:PORT="3001"; cargo run --release -p webserver
```
Tab Nén xử lý theo luồng qua file tạm: nhận file tới 4 GiB mà RAM server gần như không đổi.
Nên dùng `--release`: các phần xử lý nặng (regex, Huffman, resize ảnh) nhanh hơn bản debug khoảng 10 lần.

## Demo CLI
```bash
powershell -ExecutionPolicy Bypass -File scripts\demo.ps1
```
Server demo chạy trên một cổng trống riêng, không đụng tới dashboard đang mở ở cổng 3000, và tự tắt khi script kết thúc.
Thêm `-KeepServer` nếu muốn giữ nó chạy tiếp.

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
cargo test                                         # 99 test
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
#    thao tác áp theo thứ tự: --resize WxH | --width/--height → --crop x,y,w,h → --grayscale → --brightness N
#    --recursive để duyệt thư mục con; file hỏng chỉ báo lỗi, không dừng cả lô
#    với -o, cấu trúc thư mục con được giữ nguyên (photos/2024/a.png -> out/2024/a.png), không ghi đè file trùng tên
#    không có -o: ghi cạnh ảnh gốc thành *_out.*; chạy lại sẽ không xử lý lại các file *_out đó
```

Chi tiết thiết kế xem `docs/SPEC.md`; kế hoạch xem `docs/PLAN.md`.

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

## Yêu cầu
- Rust stable (cài qua https://rustup.rs). Máy này dùng host `x86_64-pc-windows-gnu`.
- `webserver` cần trình biên dịch C (mingw `gcc`) cho SQLite bundled; 4 công cụ còn lại là Rust thuần.

## Build & test
```bash
cargo build            # build cả workspace
cargo test             # chạy test
```

## Cách dùng từng công cụ
```bash
# 1) minigrep — tìm "TODO" trong thư mục src, không phân biệt hoa thường
cargo run -p minigrep -- -i "TODO" src/

# 2) squeeze — nén rồi giải nén
cargo run -p squeeze -- compress big.txt -o big.huf
cargo run -p squeeze -- decompress big.huf -o out.txt

# 3) webserver — chạy API ở http://127.0.0.1:3000
cargo run -p webserver
#   curl -X POST localhost:3000/tasks -H 'content-type: application/json' -d '{"title":"học Rust"}'
#   curl localhost:3000/tasks

# 4) loganalyzer — thống kê file log
cargo run -p loganalyzer -- access.log --top 10
cargo run -p loganalyzer -- access.log --json

# 5) imgcli — resize hàng loạt ảnh trong ./photos ra ./out
cargo run -p imgcli -- resize --width 800 ./photos -o ./out
```

Chi tiết thiết kế xem `docs/SPEC.md`; kế hoạch xem `docs/PLAN.md`.

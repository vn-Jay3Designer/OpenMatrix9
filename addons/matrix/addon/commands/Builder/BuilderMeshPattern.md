# Mesh Pattern

Lưới hoa văn hở (tổ ong, quả trám, ô vuông, tròn, hữu cơ, filigree) trên CPlane, quấn theo ring rail hoặc phủ lên mặt đang chọn.

- **Mã lệnh:** `BuilderMeshPattern`
- **Vị trí:** menu Builder, sau các icon có sẵn (icon đi kèm add-on, chỉ hiện khi add-on bật)
- **Icon:** `icons/BuilderMeshPattern.svg` (trong gói add-on)
- **Gọi bằng dòng lệnh:** `BuilderMeshPattern`, `MeshPattern`, `Lattice`
- **Cách chạy:** từng bước trên dòng lệnh, kèm bảng BUILDERS; Enter để tạo, Esc để huỷ

## Cách dùng

1. Chọn ring rail hoặc mặt (không chọn gì thì làm tấm phẳng trên CPlane).
2. Chỉnh kiểu, số ô, bản rộng, nan, dày.
3. Enter.

## Tuỳ chọn (lệnh phụ)


| Dòng lệnh | Ý nghĩa | Mặc định | Khoảng |
|---|---|---|---|
| `Pattern=` | Pattern | honeycomb | honeycomb, diamond, square, circle, organic, filigree |
| `Target=` | Target | auto | auto, flat, rail, surface |
| `URepeat=` | U Repeat | 12 | 2 … 40 |
| `VRepeat=` | V Repeat | 3 | 1 … 20 |
| `BandWidth=` | Band Width | 6 | 1 … 40 |
| `Length=` | Length | 24 | 2 … 120 |
| `StrutWidth=` | Strut Width | 0.75 | 0.4 … 4 |
| `Thickness=` | Thickness | 1.2 | 0.4 … 6 |
| `BorderRails=` | Border Rails | Yes |  |

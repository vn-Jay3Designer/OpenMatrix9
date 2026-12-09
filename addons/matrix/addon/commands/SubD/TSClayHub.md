# TSClay Hub

Bảng TSClay: mọi công cụ TSClay (Clayoo + T-Splines) trong một lệnh. Chọn công cụ trong bảng BUILDERS (hoặc gõ Tool=…), lệnh chạy công cụ đó ngay; chuột phải để chạy lại công cụ vừa dùng.

- **Mã lệnh:** `TSClayHub`
- **Vị trí:** menu SubD, sau các icon có sẵn (icon đi kèm add-on, chỉ hiện khi add-on bật)
- **Icon:** `icons/TSClayHub.svg` (trong gói add-on)
- **Gọi bằng dòng lệnh:** `TSClayHub`, `tsHub`, `TSClay`
- **Cách chạy:** từng bước trên dòng lệnh, kèm bảng BUILDERS; Enter để tạo, Esc để huỷ

## Cách dùng

1. Gọi TSClayHub.
2. Chọn công cụ trong bảng BUILDERS (Tool).
3. Làm theo câu nhắc của công cụ.
4. Chuột phải để lặp lại.

## Tuỳ chọn (lệnh phụ)


| Dòng lệnh | Ý nghĩa | Mặc định | Khoảng |
|---|---|---|---|
| `Tool=` | Công cụ | sphere | box, sphere, cylinder, cone, torus, plane, pipe, loft, revolve, from_curve, from_surface, from_mesh, select_loop, select_ring, paint, select_all, select_none, grow, shrink, invert, edit_points, edit_item, extrude, extrude_curve, inset, offset, divide, knife, insert_point, slide, bridge, append, fill, merge, weld, unweld, collapse, flatten, make_uniform, symmetry, thicken, crease, remove_creases, weight, level, smooth, to_nurbs |
| `Levels=` | Mức làm mịn khi tạo (0 = lồng) | 0 | 0 … 4 |
| `Faces=` | Số mặt mỗi cạnh | 2 | 1 … 32 |
| `Sides=` | Số cạnh vòng | 8 | 3 … 64 |

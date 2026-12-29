# Emboss

Hoa văn nổi từ đường, ảnh, vật hoặc nét cọ: mỗi lớp thêm, trừ hoặc thay lớp trước, ra khối kín, mặt cong hoặc ảnh.

- **Mã lệnh:** `EmbossClayEmboss`
- **Vị trí:** menu Emboss, ô số 4
- **Icon:** `Resources/icons/emboss-minimal/EmbossClayEmboss.svg`
- **Gọi bằng dòng lệnh:** `EmbossClayEmboss`, `Emboss`, `ClayEmboss`
- **Cách chạy:** nhấn Enter hoặc nhấp phải trong vùng vẽ để gửi giá trị hay xác nhận bước hiện tại. Esc để huỷ. [Chuột và phím tắt](../../surface-input.md)

## Cách dùng

1. Chọn đường kín, đường hở hoặc vật, Enter.
2. Chỉnh OperationType, Profile, Height, Style; AddOperation để thêm lớp.
3. Enter.

## Tuỳ chọn (lệnh phụ)

- OperationType: ByProfile theo biên dạng, Extrude vách thẳng, Geometry từ vật, Revolve xoay đường hở, Texture và Stamp từ ảnh, CarbonCopy ảnh phủ cả hoa văn, CarbonCopyByBrush ảnh hiện theo cọ, Brush cọ, Smooth làm mượt.
- ProfileCurve: lấy đường hở làm biên dạng; SaveProfile cất vào thư viện.
- Style: Add, Subtract, Highest, Lowest, Absolute.
- Type: Core, Mesh, Thickness, Symmetry, Surface (mặt cong), Image (ảnh cao độ 16 bit).
- AutoSmooth, DeleteInsideRegion, MoveUp, MoveDown, SaveProject, LoadProject.

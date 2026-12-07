# Text on Curve

Chữ theo đường cong bằng font đã cài trong Windows: viền chữ là curve chính xác; Extrusion > 0 thành khối chữ.

- **Mã lệnh:** `TextOnCurve`
- **Vị trí:** menu Builder, ô số 5
- **Icon:** `Resources/icons/builder-minimal/TextOnCurve.svg`
- **Gọi bằng dòng lệnh:** `TextOnCurve`, `TextOnCurve`, `ClayEmbossTextOnCurve`
- **Cách chạy:** từng bước trên dòng lệnh, kèm bảng BUILDERS; Enter để tạo, Esc để huỷ

## Cách dùng

1. Chọn đường cong.
2. Gõ chữ, chọn font (Bold/Italic), chỉnh Text Height, Text Spacing, Alignment, Orientation, Angle.
3. Extrusion = 0: chỉ viền curve; > 0: khối chữ (Both Sides: hai phía).
4. Enter.

## Tuỳ chọn (lệnh phụ)


| Dòng lệnh | Ý nghĩa | Mặc định | Khoảng |
|---|---|---|---|
| `Text=` | Text | OM9 |  |
| `Font=` | Font | Arial | Arial, Arial Black, Bahnschrift, Calibri, Cambria, Candara, Comic Sans MS, Consolas, Constantia, Corbel, Courier New, Franklin Gothic Medium, Gabriola, Georgia, Impact, Lucida Console, Palatino Linotype, Segoe Print, Segoe Script, Segoe UI, Tahoma, Times New Roman, Trebuchet MS, Verdana |
| `FontName=` | Other installed font |  |  |
| `Bold=` | Bold | No |  |
| `Italic=` | Italic | No |  |
| `Alignment=` | Alignment | left | left, center, right, justify |
| `Orientation=` | Orientation | bottom | top, center, bottom |
| `Extrusion=` | Extrusion | 0.5 | 0 … 50 |
| `BothSides=` | Both Sides | No |  |
| `Angle=` | Angle | 0 | -180 … 180 |
| `MirrorLR=` | Mirror Left/Right | No |  |
| `MirrorTB=` | Mirror Top/Bottom | No |  |
| `TextHeight=` | Text Height | 2 | 0.1 … 100 |
| `TextSpacing=` | Text Spacing | 0.2 | -5 … 50 |
| `Start=` | Start | 0 | 0 … 10000 |
| `End=` | End | 0 | 0 … 10000 |
| `Flip=` | Flip | No |  |

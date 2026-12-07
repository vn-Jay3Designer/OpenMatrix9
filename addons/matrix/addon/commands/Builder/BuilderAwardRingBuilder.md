# Award Ring Builder

Tạo mặt nhẫn Award (Bezel / Flutes / Starburst / Text) đặt trên signet hoặc CPlane; hỗ trợ đá giữa.

- **Mã lệnh:** `BuilderAwardRingBuilder`
- **Vị trí:** menu Builder, ô số 7
- **Icon:** `Resources/icons/builder-minimal/BuilderAwardRingBuilder.svg`
- **Gọi bằng dòng lệnh:** `BuilderAwardRingBuilder`, `AwardRing`
- **Cách chạy:** từng bước trên dòng lệnh, kèm bảng BUILDERS; Enter để tạo, Esc để huỷ

## Cách dùng

1. Chọn signet hoặc đường ray (tuỳ chọn).
2. Chọn chế độ (Bezel, Flutes, Starburst, Text) và chỉnh kích thước.
3. Enter.

## Tuỳ chọn (lệnh phụ)


| Dòng lệnh | Ý nghĩa | Mặc định | Khoảng |
|---|---|---|---|
| `OuterX=` | Outer X Size | 14 | 1 … 30 |
| `OuterY=` | Outer Y Size | 12 | 1 … 30 |
| `OuterZ=` | Outer Z Height | 2 | 0 … 5 |
| `Stone=` | Center Stone | 0 | 0 … 20 |
| `Union=` | Union With Signet | No |  |
| `AwardMode=` | Award Mode | bezel | bezel, flutes, starburst, text |
| `InnerX=` | Inner X Size | 11 | 1 … 25 |
| `InnerY=` | Inner Y Size | 9 | 1 … 25 |
| `InnerZ=` | Inner Z Height | 1.2 | 0 … 5 |
| `ZOffset=` | Z Offset | 0 | -40 … 40 |
| `BezelWidth=` | Bezel Width | 0.8 | 0.1 … 3 |
| `BezelHeight=` | Bezel Height | 0.8 | 0.1 … 3 |
| `FlutesCount=` | Flutes Count | 16 | 1 … 40 |
| `FlutesWidth=` | Flutes Width | 0.6 | 0.1 … 3 |
| `FlutesHeight=` | Flutes Height | 0.8 | 0.1 … 10 |
| `FlutesXAngle=` | Flutes X Angle | 0 | -45 … 45 |
| `FlutesZAngle=` | Flutes Z Angle | 0 | -60 … 60 |
| `FlutesZOffset=` | Flutes Z Offset | 0.2 | 0 … 3 |
| `StarburstCount=` | Starburst Count | 12 | 4 … 40 |
| `StarburstInnerHeight=` | Inner Height | 0.3 | 0.1 … 3 |
| `StarburstOuterHeight=` | Outer Height | 0.9 | 0.1 … 3 |
| `AwardText=` | Award Text | OM9 |  |
| `AwardFont=` | Font | Arial | Arial, Arial Black, Bahnschrift, Calibri, Cambria, Candara, Comic Sans MS, Consolas, Constantia, Corbel, Courier New, Franklin Gothic Medium, Gabriola, Georgia, Impact, Lucida Console, Palatino Linotype, Segoe Print, Segoe Script, Segoe UI, Tahoma, Times New Roman, Trebuchet MS, Verdana |
| `AwardFontName=` | Other installed font |  |  |
| `AwardBold=` | Bold | No |  |
| `AwardItalic=` | Italic | No |  |
| `AwardTextHeight=` | Text Height | 0.6 | -3 … 3 |
| `TextStartAngle=` | Text Starting Angle | 0 | 0 … 360 |
| `TextEndAngle=` | Text Ending Angle | 180 | 0 … 360 |
| `TextOrientation=` | Orientation | normal_top | normal_top, mirror_top, normal_bottom, mirror_bottom |
| `MirrorAngle=` | Mirror Angle | No |  |
| `TextMirrorAngle=` | Text Angle Mirrored | 15 | 0 … 85 |
| `TextTopOffset=` | Text Top Offset | 0.3 | 0 … 3 |
| `TextBottomOffset=` | Text Bottom Offset | 0.3 | 0 … 3 |
| `TextLeftOffset=` | Text Left Offset | 0.3 | 0 … 3 |
| `TextRightOffset=` | Text Right Offset | 0.3 | 0 … 3 |

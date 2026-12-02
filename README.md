<div align="center">

<img src="docs/screenshot.png" width="264" alt="SysHud">

# SysHud

**Лёгкий прозрачный оверлей FPS / CPU / RAM для Windows 10/11**

[![Windows](https://img.shields.io/badge/Windows-10%20%2F%2011-0078D6?style=flat-square)](https://www.microsoft.com/windows)
[![Rust](https://img.shields.io/badge/Rust-Win32-DEA584?style=flat-square)](https://www.rust-lang.org)
[![Size](https://img.shields.io/badge/exe-~250%20KB-4CAF50?style=flat-square)](#сборка)
[![No deps](https://img.shields.io/badge/dependencies-none-9C27B0?style=flat-square)](#как-это-работает)

</div>

---

## Что это

Отдельная маленькая программа для Windows: прозрачная панель **FPS / CPU / RAM**
поверх всех окон. Не мод, не плагин, не требует установки — один `.exe`.
Настройки открываются из иконки в системном трее.

```
FPS 165 | CPU 5% | RAM 11.9/16 GB
```

## Возможности

- **FPS** — реальная частота композитора DWM (обновляется через `DwmFlush`).
- **CPU** — общая загрузка процессора (`GetSystemTimes`), со сглаживанием.
- **RAM** — занято/установлено в ГБ, например `11.9/16 GB`.
- **Прозрачность от 10% до 100%** шагом 10% — прямо из меню трея.
- **Позиция**: 4 угла экрана или **«Своя (перетащить мышью)»** — оверлей можно
  поставить в любое место, позиция запоминается.
- Фон-плашка включается/выключается; без фона остаётся только текст с мягкой тенью.
- Topmost, **click-through** (клики проходят сквозь), без рамки и без кнопки на панели задач.
- Цвета: жёлтый при высокой нагрузке, красный при критической.
- Автозапуск с Windows.
- **Нет зависимостей** — только Win32, release-exe ~250 КБ.

## Скачать

Готовый `syshud.exe` лежит в [Releases](https://github.com/Twister572/syshud/releases).

## Быстрый старт

1. Скачай `syshud.exe`.
2. Запусти (установка не нужна).
3. Иконка появится в трее — возможно, в скрытых значках (`^`).
4. Клик по иконке открывает меню настроек.

## Меню в трее

- Показывать оверлей
- Показывать FPS / CPU / память (по отдельности)
- Фон (квадрат)
- **Позиция** → сверху слева/справа, снизу слева/справа или «Своя (перетащить мышью)»
- **Прозрачность** → 10% … 100% с шагом 10%
- Запускать с Windows (`HKCU\...\Run`)
- Выход

### Своя позиция

Выбери **«Позиция → Своя (перетащить мышью)»** — оверлей подсветится фиолетовой
рамкой и станет видимым на 100%. Зажми **ЛКМ** и перетащи, отпусти — позиция
сохранится. **ПКМ** завершает режим сразу; если ничего не делать, он сам
выключится через 20 секунд. После этого оверлей снова становится click-through.

## Настройки

Сохраняются в `%APPDATA%\syshud\config.ini`:

```ini
visible=1
fps=1
cpu=1
ram=1
bg=1
corner=0
pos_x=0
pos_y=0
opacity=100
```

| Ключ | Значение |
|---|---|
| `visible` | показывать оверлей |
| `fps`, `cpu`, `ram` | какие сегменты рисовать |
| `bg` | фон-плашка |
| `corner` | `0` — сверху слева, `1` — сверху справа, `2` — снизу слева, `3` — снизу справа, `4` — своя позиция |
| `pos_x`, `pos_y` | координаты своей позиции (в пикселях) |
| `opacity` | прозрачность 10…100 (шаг 10) |

## Сборка

Нужен Rust (stable) и MSVC toolchain.

```sh
cargo build --release
```

Готовый файл: `target\release\syshud.exe`.

## Требования

- Windows 10 или 11 (x64).
- Для запуска ничего дополнительно не нужно.
- Для сборки — Rust + MSVC Build Tools.

## Как это работает

- **FPS** — поток вызывает `DwmFlush()` и считает кадры в скользящем окне 1 секунда;
  значение публикуется 5 раз в секунду, чтобы цифра не «скакала».
- **CPU** — `GetSystemTimes()`, разница между замерами, сглаживание.
- **RAM** — `GlobalMemoryStatusEx()` + `GetPhysicallyInstalledSystemMemory()`.
- Оверлей — layered-окно (`UpdateLayeredWindow`) с 32-битным DIB и альфой;
  `WS_EX_TRANSPARENT` делает его click-through, `WS_EX_NOACTIVATE` не забирает фокус.
- Ширина панели пересчитывается при каждом обновлении, поэтому текст не упирается в край.

## Ограничения

- Поверх **эксклюзивного полноэкранного** режима (игры) системное окно не
  отображается — это ограничение Windows. В оконном/безрамочном режиме оверлей виден.
- FPS — частота композитора/монитора, а не счётчик кадров конкретной игры
  (для кадров игры нужен отдельный хук вроде RTSS).

## Структура

```
src/main.rs   — окно, трей, меню, настройки, отрисовка, перетаскивание
src/sys.rs    — CPU / RAM
src/win.rs    — минимальные привязки к Win32 без внешних крейтов
docs/         — скриншот
```

---

## English summary

SysHud is a tiny Windows 10/11 overlay that shows **FPS / CPU / RAM** on top of all
windows. Transparent (10–100% in 10% steps), click-through, with four corner
positions or a free custom position you can drag with the mouse. Settings live in
the tray menu and are saved to `%APPDATA%\syshud\config.ini`. Pure Rust + Win32,
no dependencies, ~250 KB release binary. Build with `cargo build --release`.

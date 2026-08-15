#!/usr/bin/env bash
# Установка системных зависимостей и первичная настройка daily-routine-widget.
# Запускать НЕ от root (sudo будет запрошен только для apt).
set -euo pipefail

if [ "$(uname)" = "Linux" ]; then
  echo "==> Системные dev-библиотеки для сборки eframe/egui на Wayland+X11"
  sudo apt-get update
  sudo apt-get install -y \
    build-essential pkg-config \
    libwayland-dev libxkbcommon-dev \
    libx11-dev libxcursor-dev libxrandr-dev libxi-dev \
    libgl1-mesa-dev
fi

if ! command -v cargo >/dev/null 2>&1; then
  echo "==> Rust не найден. Ставлю через rustup (без sudo)."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
else
  echo "==> Rust уже установлен: $(cargo --version)"
fi

echo "==> Сборка релиза"
cargo build --release

echo
echo "Готово. Бинарник: $(pwd)/target/release/daily-routine-widget"
echo "Запуск:  ./target/release/daily-routine-widget"
echo
echo "Хоткей скрыть/показать: назначь ярлык на команду"
echo "    pkill -SIGUSR1 -x daily-routine-widget"
echo "См. README.md."

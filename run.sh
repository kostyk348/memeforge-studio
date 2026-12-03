#!/usr/bin/env sh
set -e
cd "$(dirname "$0")"
if [ ! -x target/release/memeforge-studio ]; then
  echo "Сборка... первый запуск может занять несколько минут."
  cargo build --release
fi
exec ./target/release/memeforge-studio "$@"

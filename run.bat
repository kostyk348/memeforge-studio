@echo off
setlocal
cd /d "%~dp0"
if not exist target\release\memeforge-studio.exe (
  echo Сборка... первый запуск может занять несколько минут.
  cargo build --release || goto :err
)
start "" "target\release\memeforge-studio.exe" %*
exit /b 0
:err
echo Сборка не удалась. Смотрите вывод cargo выше.
pause
exit /b 1

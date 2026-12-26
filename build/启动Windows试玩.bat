@echo off
chcp 65001 >nul
setlocal

set "PROJ_DIR=U:\anti\yz\projects\TorikoNoHime_iOS"
set "GODOT_EXE=U:\anti\yz\tools\godot\Godot_v4.3-stable_win64.exe"
set "CARGO_BIN=C:\Users\Administrator\.cargo\bin"
set "PATH=%CARGO_BIN%;%PATH%"

if not exist "%PROJ_DIR%\project\bin\gal_bridge.dll" (
    echo [build] 正在编译 gal_bridge.dll ...
    pushd "%PROJ_DIR%"
    cargo build -p gal_bridge --release
    if errorlevel 1 (
        echo [ERROR] Rust 编译失败！
        popd
        pause
        exit /b 1
    )
    copy /Y "%PROJ_DIR%\target\release\gal_bridge.dll" "%PROJ_DIR%\project\bin\gal_bridge.dll" >nul
    popd
)

echo [run] 启动《虜ノ姫 ～淫魔の調律～》Godot 4.3 1:1 试玩窗口...
"%GODOT_EXE%" --path "%PROJ_DIR%\project" -- %*
endlocal

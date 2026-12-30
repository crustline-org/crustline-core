@echo off
rem Starts the desk of OpenTrack. Everything happens in a second cmd, so that
rem this window stays open and shows why it ended, whatever goes wrong there.
if "%~1"=="inner" goto inner
cmd /d /c ""%~f0" inner %*"
set "CODE=%errorlevel%"
echo.
echo The desk has stopped, code %CODE%. If you did not close it, copy the text above.
pause
exit /b %CODE%

:inner
shift /1
setlocal
cd /d "%~dp0"
if not exist crustline-desk.exe (
  echo crustline-desk.exe is not beside this file. Unpack the whole archive first.
  exit /b 1
)
set "PATH=%USERPROFILE%\.local\bin;%PATH%"

echo Looking for Git
call git --version
if errorlevel 1 (
  echo Git is not installed.
  exit /b 1
)

echo Looking for crust-release
rem This version can sign refused servers.
call crust-release approve --help 2>nul | findstr /c:"refused" >nul
if not errorlevel 1 goto signer
echo Installing crust-release
call uv tool install --reinstall "git+https://github.com/crustline-org/crustline-core@8e06da7439125238133f1ef3044193c22c263cd6#subdirectory=release"
if errorlevel 1 (
  echo crust-release could not be installed.
  exit /b 1
)
:signer

rem The password of the storage zone opentrack-servers at Bunny. Without this file,
rem the list goes only to the Hubs.
if not exist data\bunny-password.txt echo data\bunny-password.txt was not found, so Bunny does not get the list.

rem Releases of the node, if this computer has their directory.
set "RELEASES="
if exist C:\crustline-release\repo set "RELEASES=--releases C:\crustline-release"
if not defined RELEASES echo C:\crustline-release\repo was not found, so the page has no releases.

echo Starting the desk
crustline-desk.exe --data data --first approved.json %RELEASES% --network 6372757374706f63 ^
  --approved-key 025656f5b74dbc99b4d4a5a8708f48e94c98942726ed748e165f1fc47fd9d9eaca ^
  --approved-key 03981317ce3684e4d0980c858fc5420d964ac44fff41abd976a905773f4fa07b47 ^
  --approved-key 02038c73a2cf94ec441818b43e950baccea83a060c62e1df29eef205e6bc304848 ^
  --storage https://storage.bunnycdn.com/opentrack-servers/ --storage-password data\bunny-password.txt ^
  --pictures https://opentrack-server-pictures.b-cdn.net/pictures/ ^
  --hub "https://208.66.108.75:8443#998ed919049bf4709824f2c0730279b2f9a0b34a528a5d1682688423bb7ad58d" ^
  --hub "https://131.196.198.241:8443#3d34f4051b0f46b7519b11cd6ae4f6b2a43c8b741a098edb1e9d0b29b078c223" ^
  %1 %2 %3 %4
exit /b %errorlevel%

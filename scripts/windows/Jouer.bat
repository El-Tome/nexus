@echo off
rem Nexus pour Windows : recupere les mods publies par le Mac, les fait compiler par le lanceur
rem Horizon du PC, puis lance le jeu dans l'instance mon-horizon, sur le monde NexusTest.
rem "Jouer.bat titre" ouvre l'ecran titre au lieu de NexusTest.
rem Genere par scripts/windows.sh : le modifier dans le depot Nexus, pas ici.
setlocal

set "SOURCE=\\192.168.1.16\modMC\nexus-windows"
if exist "%~dp0mods" set "SOURCE=%~dp0"
if "%SOURCE:~-1%"=="\" set "SOURCE=%SOURCE:~0,-1%"
set "INSTANCE=mon-horizon"
set "LANCEUR=%LOCALAPPDATA%\Programs\Horizon Launcher\horizon-launcher.exe"
set "LOCAL=%LOCALAPPDATA%\nexus-windows"
set "JOURNAL=%LOCALAPPDATA%\nexus-windows\build.log"
set "MONDE=--world NexusTest"
if /i "%~1"=="titre" set "MONDE="

if not exist "%SOURCE%\mods" goto sans_mac
if not exist "%LANCEUR%" goto sans_lanceur

set /a ATTENTE=0
:attente
if not exist "%SOURCE%\MAJ-EN-COURS" goto copie
if %ATTENTE%==0 echo Mise a jour en cours sur le Mac, attente...
set /a ATTENTE+=1
if %ATTENTE% geq 150 goto maj_bloquee
timeout /t 2 /nobreak >nul
goto attente

:copie
type "%SOURCE%\VERSION.txt"
set /p HORIZON=<"%SOURCE%\HORIZON.txt"
rem L'ancien jeu compile sur le Mac ne sert plus.
if exist "%LOCAL%\Horizon" rmdir /s /q "%LOCAL%\Horizon"
if exist "%LOCAL%\base.txt" del "%LOCAL%\base.txt"
robocopy "%SOURCE%\mods" "%LOCAL%\mods" /MIR /R:2 /W:2 /NFL /NDL /NJH /NJS /NP
if errorlevel 8 goto echec_copie

rem Le monde de depart et les reglages ne sont poses que s'ils manquent dans l'instance.
robocopy "%SOURCE%\game" "%APPDATA%\horizon\instances\%INSTANCE%" /E /XC /XN /XO /R:1 /W:1 /NFL /NDL /NJH /NJS /NP >nul

rem La version d'Horizon des mods, installee si elle manque.
"%LANCEUR%" versions --installed | findstr /c:"%HORIZON%" >nul
if not errorlevel 1 goto compile
echo Installation d'Horizon %HORIZON%...
"%LANCEUR%" install %HORIZON%
if errorlevel 1 goto echec_horizon

:compile
echo Compilation des mods par le lanceur...
"%LANCEUR%" native-build "%LOCAL%\mods" --instance %INSTANCE% --version %HORIZON% --trust-native-code >"%JOURNAL%" 2>&1
set "ECHEC=%errorlevel%"
type "%JOURNAL%"
if not "%ECHEC%"=="0" goto echec_build
rem Le nom de la version construite (native-...) : le lanceur la joue seulement si on la nomme.
set "BUILD="
for /f "usebackq delims=" %%v in (`powershell -NoProfile -Command "$m = [regex]::Matches((Get-Content -Raw '%JOURNAL%'), 'native-[0-9a-f]+-[0-9a-f]+'); if ($m.Count) { $m[$m.Count - 1].Value }"`) do set "BUILD=%%v"
if not defined BUILD goto echec_build

"%LANCEUR%" play --instance %INSTANCE% --version %BUILD% %MONDE%
if errorlevel 1 pause
exit /b

:sans_mac
echo Dossier du Mac introuvable : %SOURCE%
echo Verifie que le Mac est allume et que le partage modMC est accessible.
pause
exit /b 1

:sans_lanceur
echo Lanceur Horizon introuvable : %LANCEUR%
echo Corrige la ligne LANCEUR en haut de Jouer.bat.
pause
exit /b 1

:maj_bloquee
echo La mise a jour sur le Mac n'a pas abouti : relance-la depuis le Mac.
pause
exit /b 1

:echec_copie
echo La copie des mods a echoue.
pause
exit /b 1

:echec_horizon
echo Impossible d'installer %HORIZON% : installe cette version depuis le lanceur Horizon, puis relance.
pause
exit /b 1

:echec_build
echo.
echo La compilation des mods a echoue : le journal est ci-dessus, et dans %JOURNAL%.
pause
exit /b 1

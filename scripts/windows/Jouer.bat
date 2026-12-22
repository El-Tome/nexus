@echo off
rem Nexus pour Windows : recupere la derniere version construite sur le Mac, puis lance le jeu.
rem Le jeu tourne depuis une copie locale (%LOCALAPPDATA%\nexus-windows) ; mondes, reglages et
rem journaux vivent dans l'instance. "Jouer.bat titre" ouvre l'ecran titre au lieu de NexusTest.
rem Genere par scripts/windows.sh : le modifier dans le depot Nexus, pas ici.
setlocal

set "SOURCE=\\192.168.1.16\modMC\nexus-windows"
if exist "%~dp0Horizon\horizon-client.exe" set "SOURCE=%~dp0"
if "%SOURCE:~-1%"=="\" set "SOURCE=%SOURCE:~0,-1%"
set "INSTANCE=%APPDATA%\horizon\instances\mon-horizon"
set "JEU=%LOCALAPPDATA%\nexus-windows"
set "MONDE=--world NexusTest"
if /i "%~1"=="titre" set "MONDE="

if not exist "%SOURCE%\Horizon\horizon-client.exe" goto sans_mac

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
rem Le jeu de base (ressources de Minecraft, ~30 000 fichiers) ne se recopie que s'il a change.
fc /b "%SOURCE%\base.txt" "%JEU%\base.txt" >nul 2>&1
if not errorlevel 1 goto mods
echo Premiere copie du jeu, environ 1 Go : quelques minutes...
robocopy "%SOURCE%\Horizon" "%JEU%\Horizon" /MIR /MT:16 /R:2 /W:2 /NFL /NDL /NJH /NJS /NP
if errorlevel 8 goto echec_copie
copy /y "%SOURCE%\base.txt" "%JEU%\base.txt" >nul
:mods
robocopy "%SOURCE%\Horizon" "%JEU%\Horizon" /MIR /XD .local /MT:16 /R:2 /W:2 /NFL /NDL /NJH /NJS /NP
if errorlevel 8 goto echec_copie

rem Le monde de depart et les reglages ne sont poses que s'ils manquent dans l'instance.
robocopy "%SOURCE%\game" "%INSTANCE%" /E /XC /XN /XO /R:1 /W:1 /NFL /NDL /NJH /NJS /NP >nul

cd /d "%INSTANCE%"
set "HORIZON_HOME=%INSTANCE%"
set "HORIZON_TELEMETRY_URL=off"
"%JEU%\Horizon\horizon-client.exe" --resources "%JEU%\Horizon\.local\horizon-client\26.3" %MONDE%
if errorlevel 1 pause
exit /b

:sans_mac
echo Dossier du Mac introuvable : %SOURCE%
echo Verifie que le Mac est allume et que le partage modMC est accessible.
pause
exit /b 1

:maj_bloquee
echo La mise a jour sur le Mac n'a pas abouti : relance-la depuis le Mac.
pause
exit /b 1

:echec_copie
echo La copie a echoue. Si le jeu est deja ouvert, ferme-le puis relance.
pause
exit /b 1

Casio Unlocked 1.0.2, for the fx-CG100 / Graph Math+ (model 876; model 875 on 02.00.0202 or 02.00.2202).
Jailbreak: installs the add-in menu (HOME, then TOOLS), then lets you pick apps: CG100+, DOOM, Bad Apple and beta games.
  On a model 876 with OS 02.20 it also makes the storage 15 MB instead of 4.7 MB, and CG100+ comes with giac.
  In the macOS build made with --features storage-875, a model 875 on 02.00 gets the same 15 MB storage.
  You plug in 3 times (USB Flash: your files are copied to this computer; OS Update: the OS is written;
  USB Flash: your files are put back), about 8 minutes, or 15 to 20 with files to save. A copy of your files stays in
  "Casio Unlocked" in your Documents. Tick "Legacy storage (4.7 MB)" to keep the old size.
  Other models and OS versions get the normal jailbreak. Restore stock OS makes the storage 4.7 MB again, the same way.
Add apps: copies apps to a calculator that's already jailbroken, and updates an older menu. Choose USB Flash on the calculator.
  The OS isn't touched.
My files: in Apps or Add apps, drop notes (.txt, .md), tables (.csv), pictures (.png, .jpg) and PDFs on the window.
  They are converted on this computer and copied over; open them in CG100+, Database, My files.
Update CG100+: puts this app's CG100+ on the calculator and nothing else. Open CG100+ with the cable in (Linux/macOS) or choose USB Flash.
Restore stock OS: puts Casio's own OS back. Your files stay; add-ins won't run until you jailbreak again.
Charge the calculator first. Plug in the cable and choose OS Update on the calculator, then pick one in the window.
Keep the cable in while it writes (about 3 minutes). After a jailbreak, plug in again and choose USB Flash to copy the menu and apps.
macOS (tested: x86_64): put the macOS binary somewhere convenient and double-click it (or run it from Terminal).
  It needs no driver. The tested 875-storage build is compiled with --features storage-875.
Linux (glibc 2.39 or newer: Mint 22, Ubuntu 24.04): tar xf casio-unlocked-linux-x86_64.tar.xz
  then ./casio-unlocked-linux-x86_64/casio-unlocked   It asks for your password before it writes.
Windows 10 or 11 (64-bit): unzip casio-unlocked-windows.zip, run casio-unlocked.exe and say Yes to the admin prompt.
  It isn't signed, so SmartScreen may say "Windows protected your PC": click More info, then Run anyway.
Updates: when a newer version is out, the first screen offers it. Nothing changes unless you press Update.
To undo a jailbreak: run it again, choose OS Update on the calculator, and press Restore stock OS.
Check the files: sha256sum -c SHA256SUMS (Linux), or certutil -hashfile casio-unlocked-windows.zip SHA256 (Windows).
The app sends its log (casio-unlocked.log, next to the app) to the Casio Unlocked team after each step and when you close it,
  so we can fix failures. It holds the steps, errors and the calculator's USB ID; your user name is taken out of paths.
  If it can't send (no internet), post casio-unlocked.log in the Casio Unlocked Discord.
Source (LGPL-3.0-or-later): https://github.com/PointOfPressure/casio-unlocked   Downloads: https://casio-unlocked.pages.dev/
CG100+ (GPL-3.0-or-later, with giac by Bernard Parisse): https://github.com/PointOfPressure/cg100-plus

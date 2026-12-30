Casio Unlocked 2.0.4, for the fx-CG100 / Graph Math+ (model 876; model 875, the older screen, is experimental).
Plug in the calculator and choose USB Flash on it. The first screen shows what fits it, with one red button:
Get CG100+: for a calculator with nothing on it yet. It gets CG100+, an add-in menu (HOME, then TOOLS) and 15 MB of storage
  instead of 4.7 MB. You plug in 3 times (USB Flash: your files are copied to this computer; OS Update: the OS is written;
  USB Flash: your files go back and CG100+ goes on). About 20 minutes, most of it waiting. A copy of your files stays in
  "Casio Unlocked" in your Documents. Other models and OS versions keep their storage size.
Update: when a newer CG100+ is out. The app downloads it. Your settings and files stay. From 1.0 to 2.0.0 the OS is written once
  more, so that ON can open CG100+ straight away (System, Power Properties, Start in CG100+): the app says so first. If you'd rather not, your CG100+ 1.0 keeps working.
Add CG100+: for a calculator that has the add-in menu but not CG100+.
Repair: when an update was cut off. One press puts it right.
Your subjects: what you study, with the exam board for each. Add or remove subjects at any time.
Games and more:
Games and apps: DOOM, Bad Apple, emulators, eActivity and more, copied to a calculator that has the menu.
Discord: help, questions and new versions. It opens in your browser.
Add files: puts your notes (.txt, .md), tables (.csv), pictures (.png, .jpg) and PDFs in CG100+ > Database > My files.
Storage size: 15 MB or 4.7 MB.
Restore stock OS: puts Casio's own OS back. Your files stay; add-ins won't run until you get CG100+ again.
Rescue: for a calculator that shows OS ERROR.
Put fresh batteries in the calculator before an OS write, and keep the cable in while it writes (about 3 minutes).
Without internet the app uses the CG100+ it has inside.
Linux (glibc 2.39 or newer: Mint 22, Ubuntu 24.04): tar xf casio-unlocked-linux-x86_64.tar.xz
  then ./casio-unlocked-linux-x86_64/casio-unlocked   It asks for your password before it writes.
Windows 10 or 11 (64-bit): unzip casio-unlocked-windows.zip, run casio-unlocked.exe and say Yes to the admin prompt.
  It isn't signed, so SmartScreen may say "Windows protected your PC": click More info, then Run anyway.
Updates of this app: when a newer version is out, the first screen offers it. Nothing changes unless you press Update.
To go back to Casio's OS: Games and more, Restore stock OS, then choose OS Update on the calculator.
Check the files: sha256sum -c SHA256SUMS (Linux), or certutil -hashfile casio-unlocked-windows.zip SHA256 (Windows).
The app sends its log (casio-unlocked.log, next to the app) to the Casio Unlocked team after each step and when you close it,
  so we can fix failures. It holds the steps, errors and the calculator's USB ID; your user name is taken out of paths.
  If it can't send (no internet), post casio-unlocked.log in the Casio Unlocked Discord.
With USB Flash it also sends CG100+'s error log from the calculator (CG100P.LOG), then empties it. It holds crashes and errors: the time,
  the CG100+ and OS version, the app that was open and the error code. Never your calculations, answers, file names or files.
Source (LGPL-3.0-or-later): https://github.com/PointOfPressure/casio-unlocked   Downloads: https://casio-unlocked.pages.dev/
CG100+ (GPL-3.0-or-later, with giac by Bernard Parisse): https://github.com/PointOfPressure/cg100-plus

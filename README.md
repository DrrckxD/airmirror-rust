# AirMirror (Rust)

Mirroring layar iPhone ke Windows **tanpa kabel**, kontrol iPhone dari PC memakai ESP32, dan **pindah data iPhone ↔ PC lewat Wi-Fi**. Ditulis ulang dari versi Python ke Rust, dengan UI kaca (glass) ala iOS.

- **Mirroring**: PC jadi AirPlay receiver (memakai [UxPlay](https://github.com/FDH2/UxPlay)). Di iPhone cukup Control Center, lalu Screen Mirroring.
- **Kontrol iPhone**: lewat ESP32 (mouse BLE untuk AssistiveTouch, ada kalibrasi otomatis) atau **lewat kabel USB tanpa ESP32** (WebDriverAgent: tap tepat, ketik, dan layar iPhone tampil lewat kabel).
- **Pindah Data (baru)**: aktifkan berbagi, scan QR pakai Kamera iPhone, lalu di Safari:
  - kirim foto, video, dan file apa pun ke PC (dengan progres),
  - ambil file dari folder berbagi PC ke iPhone,
  - kirim teks dua arah (PC → iPhone dan iPhone → PC).
  Tidak perlu app tambahan di iPhone. Setiap kali berbagi diaktifkan, link memakai token acak baru.
- **Pindah data lewat kabel**: ambil semua foto & video dari iPhone dan kirim file ke app iPhone lewat USB, lebih cepat dan tanpa jaringan.

> AirPlay hanya mengirim layar, jadi kontrol tidak lewat AirPlay. Konten ber-DRM (Netflix dkk.) tampil hitam, itu pembatasan Apple.

## Isi repo

| Path | Fungsi |
|---|---|
| `src/main.rs` | Titik masuk (eframe/egui) |
| `src/app.rs` | Jendela utama: tab Mirror, Kontrol, Pindah Data |
| `src/glass.rs` | Komponen UI glass ala iOS (kartu kaca, toggle, segmented, tab bar, alert) |
| `src/mirror.rs` | Menjalankan `uxplay.exe` dan membaca status dari log |
| `src/phone.rs` | Serial ke ESP32, gerakan kursor, kalibrasi |
| `src/win.rs` | Win32: cari jendela mirror, tangkap layar, hook mouse |
| `src/transfer.rs` | Server HTTP untuk pindah data |
| `src/usb.rs` | Mode kabel: deteksi iPhone, foto & video, kirim file ke app, menjalankan WebDriverAgent (lewat go-ios) |
| `src/wda.rs` | Klien WebDriverAgent: tap, swipe, ketik, Home |
| `src/screen.rs` | Stream layar iPhone (MJPEG) lewat kabel |
| `src/web/index.html` | Halaman yang dibuka di iPhone (ikut tertanam di .exe) |
| `bundle_uxplay.sh` | Mengumpulkan `uxplay.exe` + DLL + plugin GStreamer ke `uxplay/` |
| `esp32-mouse/` | Firmware ESP32 (PlatformIO), tidak berubah dari versi Python |

## Build (Windows)

1. Install Rust: `winget install Rustlang.Rustup`.
2. Pilih salah satu toolchain:
   - **MSVC** (standar): install *Visual Studio Build Tools* dengan workload "Desktop development with C++", lalu `cargo build --release`.
   - **GNU** (lebih ringan): `rustup default stable-x86_64-pc-windows-gnu`, install MinGW (`winget install BrechtSanders.WinLibs.POSIX.UCRT`) dan pastikan folder `mingw64\bin`-nya ada di `PATH` (dibutuhkan `dlltool` dan `as`).
3. Build:
   ```powershell
   cargo build --release
   ```
   Hasilnya `target\release\AirMirror.exe`. Kalau folder proyek berada di path yang sangat panjang dan build gagal dengan "os error 2", set `CARGO_TARGET_DIR` ke folder pendek, misal `C:\am-target`.
4. Untuk mode kabel, taruh `ios.exe` ([go-ios](https://github.com/danielpaulus/go-ios/releases), `go-ios-win.zip`) dan `WebDriverAgentRunner.ipa` (dari `WebDriverAgentRunner-Runner.zip` [rilis WebDriverAgent](https://github.com/appium/WebDriverAgent/releases), isinya dibungkus ke folder `Payload/`) di folder `tools\` di sebelah `AirMirror.exe`.
5. Siapkan UxPlay seperti versi lama (build di MSYS2 UCRT64, lalu `bash bundle_uxplay.sh`), dan taruh folder `uxplay/` di sebelah `AirMirror.exe`.

Tes unit (termasuk tes server pindah data end-to-end): `cargo test`.

## Cara pakai

### Mirroring
1. Tab **Mirror**, klik **Mulai**. Izinkan **Private networks** di Windows Firewall.
2. iPhone dan PC di Wi-Fi yang sama. Di iPhone: Control Center, Screen Mirroring, pilih nama perangkat.

### Kontrol iPhone dengan ESP32
Butuh board **ESP32 klasik** (punya Bluetooth), misal ESP32 DevKit.
1. Flash firmware:
   ```powershell
   cd esp32-mouse
   py -m pip install platformio
   py -m platformio run -t upload
   ```
2. Di iPhone: Settings, Accessibility, Touch, **AssistiveTouch** ON, lalu Devices, Bluetooth Devices, pilih **AirMirror Mouse**.
3. Tab **Kontrol**: Cari & hubungkan ESP32, nyalakan kontrol, pilih model iPhone dan kecepatan, lalu **Kalibrasi otomatis**.

Klik di area video jendela mirror ditangkap oleh hook mouse dan diteruskan ke iPhone (klik = tap, tahan lalu geser = swipe, scroll = scroll). Di luar area video mouse bekerja normal.

### Mode kabel USB (tanpa ESP32)

Pakai [go-ios](https://github.com/danielpaulus/go-ios) (`dist\tools\ios.exe`) dan [WebDriverAgent](https://github.com/appium/WebDriverAgent).

**Setup sekali:**
1. Pasang **iTunes** dan **iCloud versi web** dari apple.com, bukan versi Microsoft Store (Sideloadly butuh versi web; iTunes sekaligus memasang driver iPhone). Colok iPhone, buka kuncinya, ketuk **Percayai**.
2. Pasang [Sideloadly](https://sideloadly.io). Tarik `dist\tools\WebDriverAgentRunner.ipa` ke Sideloadly, masuk dengan Apple ID-mu, lalu **Start**.
3. Di iPhone: Settings > General > VPN & Device Management, percayai Apple ID-mu.
4. Tab **Kontrol** > **Kabel USB** > **Developer Mode**, lalu di iPhone nyalakan Settings > Privacy & Security > Developer Mode dan restart.

Apple ID gratis: tanda tangan app berlaku 7 hari. Kalau WebDriverAgent tidak mau jalan, ulangi langkah 2.

**Kontrol:** tab **Kontrol** > **Kabel USB** > **Mulai kontrol kabel** (untuk iOS 17+ otomatis membuka tunnel dan memasang developer image; pertama kali butuh internet). Lalu:
- **Buka layar iPhone**: jendela yang menampilkan layar iPhone lewat kabel (tanpa Wi-Fi/AirPlay). Klik = tap, tahan = tekan lama, geser = swipe, scroll = scroll, ketik di keyboard PC = mengetik di iPhone.
- atau nyalakan **Klik di jendela AirPlay** untuk mengendalikan lewat jendela mirror UxPlay.
Tap memakai koordinat asli iPhone, jadi tidak perlu kalibrasi.

**Pindah data lewat kabel** (tab **Pindah Data** > **Lewat kabel USB**):
- **Pilih foto & video...**: membuka galeri berisi thumbnail dari iPhone. Klik untuk memilih (Shift+klik memilih rentang), saring Foto / Video / Belum di PC, lalu **Salin ke PC**. Foto Live bisa disalin beserta videonya (toggle "Ikut video Live Photo").
  - **Preview**: klik dua kali sebuah foto/video, atau tombol **Lihat** saat kursor di atasnya. Di tampilan besar: ← → pindah, Spasi pilih/batal, Esc kembali ke galeri. **Buka asli** / **Putar video** mengambil file aslinya lewat kabel dan membukanya di app Foto / Media Player Windows (foto HEIC butuh "HEIF Image Extensions", video HEVC butuh "HEVC Video Extensions" dari Microsoft Store).
- **Salin semua yang belum ada di PC**: menyalin seluruh folder DCIM sekaligus.
- Hasil salinan ada di `folder berbagi\<nama iPhone>\<100APPLE dst>` (default `Downloads\AirMirror\<nama iPhone>`). File yang sudah ada di PC dilewati.
- **Kirim file ke app iPhone**: ke app yang mendukung berbagi file (misalnya VLC, Documents). File muncul di app Files > Di iPhone saya > nama app. iOS tidak mengizinkan menulis langsung ke app Foto.

Log go-ios ada di `%LOCALAPPDATA%\AirMirror\usb-*.log`.

### Pindah Data
1. Tab **Pindah Data**, nyalakan **Aktifkan**. Izinkan AirMirror di Windows Firewall (Private network) saat diminta.
2. Scan QR pakai Kamera iPhone, buka di Safari.
3. Di iPhone: **Kirim ke PC** untuk mengunggah, **Dari PC** untuk mengambil file, **Teks** untuk kirim/salin teks.
4. Di PC: **Kirim file ke iPhone...** menyalin file ke folder berbagi supaya muncul di iPhone. Folder default `Downloads\AirMirror`, bisa diganti.

Catatan keamanan: server hanya bisa diakses dengan token di QR, dan hanya hidup selama toggle aktif. Jangan aktifkan di Wi-Fi publik.

Argumen baris perintah: `--autostart` (langsung mulai mirroring), `--tab=Kontrol`, `--tab=Kabel` (Kontrol mode kabel), `--tab=Data`, `--share` (langsung aktifkan berbagi).

Pengaturan disimpan di `%LOCALAPPDATA%\AirMirror\settings.json`, kompatibel dengan versi Python.

## Kredit

- [UxPlay](https://github.com/FDH2/UxPlay) (GPL-3.0), mesin AirPlay receiver.
- [ESP32-BLE-Mouse](https://github.com/T-vK/ESP32-BLE-Mouse), library mouse BLE.
- [go-ios](https://github.com/danielpaulus/go-ios) (MIT) dan [WebDriverAgent](https://github.com/appium/WebDriverAgent) (BSD-3) untuk mode kabel.
- [egui/eframe](https://github.com/emilk/egui), [tiny_http](https://github.com/tiny-http/tiny-http), [qrcode](https://github.com/kennytm/qrcode-rust), [serialport-rs](https://github.com/serialport/serialport-rs).

# Audit 001, tindak lanjut (24 Desember 2026)

Disetujui pemilik: nomor 1 sampai 11. Nomor 12 sampai 19 tidak disentuh.
Format: laporan terbatas pada bagian yang diubah.

| No | Aturan | Hasil | Bukti |
|---|---|---|---|
| 1 | R-03 | PASS | Jendela 416 px logis: ketiga tab utuh, teks panjang melipat, kartu tidak lagi saling melebarkan |
| 2 | R-25 | PASS | 16 teks diukur, semuanya 4,58 atau lebih (sebelumnya terendah 1,19). Halaman iPhone: tombol 5,02, chip 5,28 |
| 3 | R-32 | PASS | Cincin putih pada semua kontrol; Tab dan Spasi memilih resolusi; alert tertutup dengan Escape |
| 4 | R-39 | PASS | Nama kontrol diperiksa lewat data aksesibilitas (tes `keyboard_and_names`) |
| 5 | R-27 | PASS | Server mati: "PC tidak menjawab", penjelasan, dan tombol "Coba lagi" yang berhasil memuat ulang. Link lama: "Link tidak berlaku lagi" |
| 6 | R-26 | PASS | Kedua tombol nonaktif sampai ESP32 dan iPhone terhubung, dengan keterangan |
| 7 | R-26 | PASS | 25 app contoh: jumlahnya disebut dan daftarnya bisa digulir |
| 8 | R-32, R-39 | PASS | Pemilih file menerima fokus dengan cincin; kolom teks berlabel; toast `aria-live` |
| 9 | R-03 | PASS | Tombol segmen dan chip 44 px |
| 10 | R-19, R-39 | PASS | Latar diam di aplikasi dan halaman iPhone; transisi mengikuti setelan kurangi gerakan. CPU saat diam, dua build berdampingan: 62,7% menjadi 0,8% satu core |
| 11 | R-39 | PASS | Toggle, segmen, dan tab bereaksi saat disorot dan ditekan; tombol nonaktif mengubah kursor |

## Klik yang diuji (R-35)

- Tab Kontrol dan Pindah Data: berpindah.
- Toggle Suara dan segmen 720p: pengaturan tersimpan berubah.
- Tab lalu Spasi: resolusi berubah.
- "Aktifkan di jendela mirror" tanpa ESP32: muncul alert, Escape menutupnya, toggle kembali mati.
- Halaman iPhone: pindah tab, Coba lagi, kirim teks, unggah file. Teks dan file sampai di server tiruan.

## Belum diuji

- iPhone asli, ESP32, dan pembaca layar sungguhan.
- Tombol yang butuh perangkat atau membuka dialog Windows: Mulai, kontrol kabel, galeri dari iPhone, Buka folder, Ganti folder, Kirim file.
- Perubahan pada galeri dan preview (cincin fokus, tombol V) baru lolos kompilasi, belum dicoba.
- CPU diukur saat jendela tidak tampil di layar; angka saat jendela terlihat bisa berbeda.

## Lain-lain

- Tes: 20 lulus, 3 di antaranya baru.
- `src/uitest.rs` adalah alat uji klik dan tangkapan gambar, hanya ada di build debug.

Untouched blocks (outside this edit): N/A

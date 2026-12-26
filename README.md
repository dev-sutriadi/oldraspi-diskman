# Ruztpi Disk (`rdisk`)

Pasang, lepas, partisi, format, dan periksa USB dan kartu SD, serta lihat sisa ruang kartu SD, di **Raspberry Pi 1** (ARMv6) dengan
Alpine Linux 3.25 armhf dan X11. Ditulis dalam Rust dan digambar oleh CPU, tanpa GTK atau Qt.

![Jendela Ruztpi Disk](docs/tampilan.png)

**Status:** pratinjau. Sudah diuji di emulator (ARM1176 dan USB tiruan di QEMU), **belum** di Raspberry Pi asli.

## Memakai

| Tombol | Kunci | Guna |
|---|---|---|
| Pasang | P, Enter | Memasang USB di `/media/<label>` |
| Buka | B, Enter | Membuka isinya di Ruztpi File Manager |
| Lepas | L | Menulis sisa data, melepas semua partisi, lalu mematikan USB itu |
| Atur... | A | Format atau hapus partisi, buat partisi di ruang kosong, atau kosongkan seluruh disk |
| ScanDisk | S | Periksa dan perbaiki disk, atau cari berkas aplikasi yang rusak |

Panah memilih baris, F5 memindai ulang, Esc menutup. `rdisk --list` mencetak daftarnya di terminal.
Bahasanya Indonesia, atau Inggris bila `LANG` diawali `en`.

USB dikenali otomatis saat dicolokkan. Sistem berkas: FAT32, exFAT, ext2/3/4, ISO 9660, dan NTFS
(perlu driver `ntfs3` atau paket `ntfs-3g`).

## ScanDisk

Untuk kerusakan akibat listrik mati di tengah jalan.

- **USB:** pilih partisinya, lalu *Periksa saja* atau *Periksa dan perbaiki* (FAT32, exFAT, ext2/3/4). Disknya
  dilepas dulu dan tetap terlepas sesudahnya. NTFS diperiksa di Windows.
- **Kartu SD:** *Periksa kartu SD saat mulai ulang*. Partisi boot, sistem, dan Data diperiksa sebelum dipakai.
  Selama beberapa menit layar tidak menampilkan kemajuan, jadi jangan cabut listrik. Perbaikan bisa menghapus
  berkas yang rusak parah. Ringkasannya ada di *Hasil pemeriksaan kartu SD*, rinciannya di
  `/boot/rdisk-scandisk.log`. Dari komputer lain, pemeriksaan bisa diminta dengan membuat berkas kosong
  bernama `rdisk-scandisk` di partisi boot.
- **Aplikasi:** *Periksa aplikasi yang rusak* mencocokkan berkas semua paket dengan `apk audit`, lalu memasang
  ulang yang rusak atau hilang (perlu internet). Bila versi yang terpasang sudah tidak ada di repositori, versi
  barunya yang dipasang. Paket kernel dan bootloader tidak disentuh. Pemeriksaan ini perlu beberapa menit.

Kartu SD atau pembacanya yang rusak secara fisik (`I/O error`) tidak bisa diperbaiki dengan ScanDisk: salin
berkas Anda dan ganti kartunya.

## Pengaman

- Hanya USB yang bisa dipasang atau dilepas. Kartu SD hanya ditampilkan dan diperiksa saat boot.
- Disk yang dipakai sistem (misalnya `/` di USB, atau swap) tidak bisa dilepas.
- Pelepasan tidak pernah dipaksa. Bila masih ada program yang memakai USB, namanya ditampilkan.
- Format dan partisi hanya untuk USB, termasuk kartu SD lain di pembaca USB. Kartu sistem tidak bisa diubah.
- Sebelum menghapus, nama dan ukuran disk ditampilkan. Enter saja berarti Batal.
- Pilihan sistem berkas: exFAT, FAT32, atau ext4. Nama paling panjang 11 huruf.
- Disk dengan partisi *extended* hanya bisa diformat per partisi atau dikosongkan seluruhnya.
- Semua perubahan memakai `sudo`. Kata sandi ditanyakan bila perlu dan hanya dikirim ke `sudo`.

## Membangun

```sh
cargo test
cargo build --release --target arm-unknown-linux-musleabihf
```

## Pemasangan paket

| Berkas | Tujuan |
|---|---|
| `rdisk` | `/usr/bin/rdisk` |
| `packaging/rdisk.desktop` | `/usr/share/applications/` |
| `assets/disk-{16,32,48}.png` | `/usr/share/icons/hicolor/<n>x<n>/apps/ruztpi-disk.png` |
| `packaging/rdisk-scandisk.initd` | `/etc/init.d/rdisk-scandisk` (layanan boot, `rc-update add rdisk-scandisk boot`) |
| `assets/disk-16.argb` | `/usr/share/rdesk/icons/ruztpi-disk.argb` (ikon menu Start, rdesk 0.5.0) |

Yang dibutuhkan saat berjalan: `font-dejavu`, `sudo` (atau `sudo-rs`), `sfdisk`, `dosfstools`, `exfatprogs`, dan
`e2fsprogs`.

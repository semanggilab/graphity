<div align="center">

# Graphity

**Mesin knowledge graph terpadu yang local-first, oleh Semanggi.**

Graphity menghubungkan kode sumber, dokumen, requirement, konsep, arsitektur, dan pengujian ke dalam satu graf yang terhubung dengan bukti, sehingga agen AI maupun manusia mendapat konteks yang *berdasar* dan dapat ditelusuri, bukan tebakan. Graphity tidak pernah mengubah sumber yang diindeksnya.

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#lisensi)
[![Rust](https://img.shields.io/badge/rust-1.96-orange.svg)](rust-toolchain.toml)

[English](README.md) · [简体中文](README.zh-CN.md) · **Bahasa Indonesia**

> **Status: persiapan v1.0.0. Biner yang sudah dirilis tersedia di [GitHub Releases](https://github.com/semanggilab/graphity/releases).** Graphity dibangun di atas fondasi GroundGraph (lihat [Kredit](#kredit-dan-upstream)). Crate, library, dan executable (`graphity`, `graphity-mcp`) memakai nama Graphity; konfigurasi dan data mode repositori memakai `.graphity.yaml` dan `.graphity/`. Sebagian variabel lingkungan `GROUNDGRAPH_*` masih memakai nama upstream.

**Dokumentasi:** lihat [indeks dokumentasi](docs/README.md) untuk semua panduan, ADR, dan dokumen referensi.

</div>

---

## Apa itu Graphity?

Kebanyakan alat hanya mengindeks kode, atau hanya dokumen. Graphity membangun **satu** knowledge graph atas semua yang menyusun sebuah proyek, dan menjawab *"ini untuk apa, apa buktinya, dan seberapa segar jawabannya?"*

### Konsep inti

- **Workspace** — batas isolasi wajib. Satu basis data graf logis per workspace; tidak ada pencarian lintas workspace secara implisit. Data runtime mode workspace berada di `~/.graphity/` (`$GRAPHITY_HOME`), di luar repositori yang diindeks.
- **Proyek dan sumber (source)** — workspace berisi proyek; proyek memiliki sumber (repositori kode, folder dokumentasi, atau campuran). Sebuah sumber dapat dibagikan ke seluruh workspace. Jika `--project` dihilangkan, pencarian mencakup semua proyek yang berwenang dan sumber bersama; filter proyek dan sumber saling beririsan.
- **Graf node dan edge** — file, section, simbol, requirement, konsep, tes, dan lainnya (node), dihubungkan oleh relasi seperti memanggil, merujuk, mengimplementasikan, memverifikasi, mendokumentasikan (edge). Disimpan di SQLite dengan pencarian teks penuh FTS5.
- **Provenance dan bukti** — setiap klaim menyimpan sumber, revisi, kesegaran, dan cakupannya. Klaim deterministik, deklaratif, dan hasil inferensi dibedakan; tautan inferensi atau tes yang tertaut tidak pernah disajikan sebagai implementasi terverifikasi atau tes yang lulus.
- **Inkremental sejak awal** — perubahan dilacak per file dan per section. Pembaruan tanpa perubahan tidak memanggil extractor maupun model; hasil yang kedaluwarsa atau parsial tetap ditandai jelas.
- **Struktural dulu, semantik bila perlu** — ekstraksi struktural (mis. tree-sitter, parser dokumen) selalu berjalan lebih dulu. Ekstraksi berbantuan model bersifat opsional, menghasilkan *kandidat* yang berdasar (bukan fakta) di bawah anggaran dan kebijakan, dan konten yang tidak tepercaya diperlakukan sebagai data, bukan instruksi.
- **Local-first dan non-invasif** — pencarian exact, FTS/BM25, dan graf adalah default; embedding/RAG tidak diwajibkan. Graphity tidak mengubah file sumber maupun status Git yang diindeks.

### Arsitektur

```mermaid
flowchart TD
  subgraph IF["Antarmuka"]
    CLI["CLI"]
    MCP["MCP (stdio)"]
    API["REST / Rust SDK"]
  end
  CLI --> SVC
  MCP --> SVC
  API --> SVC
  SVC["Lapisan layanan<br/>cakupan workspace + otorisasi"] --> REG[("registry.sqlite<br/>workspace, proyek, sumber")]
  SVC --> Q["Layanan query<br/>exact + FTS/BM25 + graf"]
  SVC --> J["Koordinator ingest<br/>deteksi delta, anggaran"]
  J --> S["Extractor struktural<br/>dokumen, tree-sitter"]
  J -.-> W["Worker semantik opsional<br/>terbatas, tervalidasi"]
  S --> N["Normalizer<br/>identitas kanonis, cek skema"]
  W -.-> N
  N --> R["Resolver<br/>bukti, kontradiksi"]
  R --> D["Delta writer<br/>satu penulis, atomik"]
  D --> DB[("graph.sqlite + FTS5<br/>satu per workspace")]
  Q --> DB
  classDef planned stroke-dasharray: 5 5
```

Cara membaca (garis solid sudah ada saat ini; garis putus-putus opsional atau direncanakan):

- **Antarmuka** — CLI dan server MCP stdio memanggil lapisan layanan yang sama. REST dan Rust SDK tersedia.
- **Registry** — satu berkas SQLite kecil berisi workspace, proyek, dan sumber; hanya metadata. Setiap permintaan diikat ke satu workspace sebelum pengambilan data apa pun.
- **Jalur ingest** — koordinator mendeteksi delta file/section, extractor struktural berjalan lebih dulu, dan worker semantik opsional yang terbatas hanya menambah *kandidat*. Extractor mengembalikan batch bertipe; tidak pernah menulis graf.
- **Normalisasi → resolusi → tulis** — identitas dikanonkan, relasi dan bukti direkonsiliasi (kontradiksi ditandai, bukan digabung), dan satu penulis per workspace melakukan commit atomik beserta pembaruan FTS. Generasi baru diterbitkan hanya setelah commit berhasil.
- **Query** — hanya membaca snapshot yang sudah di-commit, menerapkan cakupan lebih dulu, dan mengembalikan hasil terbatas beserta kesegaran dan bukti.

### Menggabungkan GroundGraph dan Graphify

<p align="center"><img src="docs/images/graphity-arch-1.svg" alt="Graphity dibangun di atas GroundGraph untuk ekstraksi struktural dan mengadopsi konsep ekstraksi semantik dari Graphify." width="420"></p>

Graphity menggabungkan dua gagasan dalam satu mesin:

- **Dari GroundGraph** — ekstraksi struktural dalam Rust native (tree-sitter, scanner dokumen), graf SQLite yang terhubung dengan bukti, pencarian, dan analisis dampak. Inilah fondasi kode tempat Graphity dibangun.
- **Dari Graphify** — konsep *ekstraksi semantik*: memakai model untuk mengambil konsep dan relasi dari konten berbentuk prosa. Graphity mengadopsi konsep ini di balik sebuah provider adapter. Keluaran model selalu berupa *kandidat* yang berdasar, bukan fakta, dan berjalan di bawah anggaran serta kebijakan.

Sebuah resolver relasi terpadu lalu menautkan kode, dokumen, requirement, dan tes, sedangkan delta engine inkremental hanya menyimpan apa yang berubah. Belum ada kode atau API Graphify yang diintegrasikan maupun diaudit; saat ini hanya worker perintah lokal generik yang didukung.

### Lapisan

<p align="center"><img src="docs/images/graphity-arch-2.svg" alt="Graphity: lapisan ekstensi di atas fondasi GroundGraph, ditargetkan sebagai pengganti drop-in GroundGraph." width="420"></p>

Graphity dibangun di atas fondasi GroundGraph dan ditargetkan sebagai **pengganti drop-in (drop-in replacement) untuk GroundGraph**: fondasi menyediakan kemampuan struktural dan Graphity menambahkan lapisan ekstensi. Crate dan biner sudah memakai nama Graphity. Kompatibilitas drop-in masih merupakan tujuan yang belum diverifikasi.

- **Graphity Extension Layer** — manajemen workspace dan proyek, delta controller inkremental, resolusi relasi lintas proyek, cakupan query dan kontrol akses, serta tampilan revisi untuk repositori yang diindeks.
- **GroundGraph Foundation** — model inti dan bukti, ekstraksi kode dan dokumen, analisis dan pencarian, penelusuran requirement, serta analisis tes dan dampak.
- **Penyimpanan** — satu knowledge graph SQLite per workspace dengan FTS5 dan bukti.

Antarmuka mencakup CLI, MCP, REST, dan Rust SDK. Diagram pertama menuliskan penyimpanan "SQLite / LadybugDB"; dalam rencana saat ini SQLite + FTS5 adalah satu-satunya penyimpanan otoritatif, dan penyimpanan graf alternatif tidak dijanjikan.

### Peta jalan

| Tahap | Target | Cakupan |
|---|---|---|
| T1 | v0.1.0 | Model workspace/proyek/sumber, SQLite + FTS5, dokumen teks dan terstruktur, struktur kode, ekstraksi semantik, delta file dan section, rekonsiliasi, CLI dan MCP, backup/restore |
| T2 | v0.2.0 | PDF/Office/media, tampilan branch/worktree bersamaan untuk proyek yang diindeks, riwayat, intelijen rekayasa lebih dalam |
| T3 | v1.0.0 | Ekosistem provider, keamanan produksi, observabilitas, visualisasi sesuai permintaan, installer, REST dan SDK publik |

Pengembangan T1–T3 telah selesai dan v1.0.0 sedang disiapkan. Lihat panduan [dokumen dan media](docs/graphity-office-media.md), [tampilan revisi](docs/graphity-revision-views.md), [riwayat](docs/graphity-history.md), [intelligence](docs/graphity-intelligence.md), dan [integrasi](docs/graphity-integration.md).

### Kemampuan code-intelligence warisan upstream

Kebanyakan alat "code intelligence" menjawab *"di mana simbol ini?"*. Graphity juga menjawab *"kode ini **untuk apa**, dan apa buktinya?"*

Kode diindeks menjadi graf SQLite berisi **node** (simbol, file, dokumen, requirement, tes, route, tabel DB…) dan **edge** (calls, references, implements, verifies, persists…), dengan bukti dan provenance yang tersedia. Di atasnya tersedia pencarian kode, analisis dampak, deteksi kode mati, ekstraksi fakta perilaku, serta alur AI **mengusulkan → manusia mengonfirmasi** untuk mencatat logika bisnis.

- **Non-invasif (nol write-back).** Graphity tidak pernah mengedit, memberi anotasi, atau melakukan commit pada kode Anda. Cache indeks berada di workspace yang dikonfigurasi; deklarasi manusia dan paket kerja migrasi disimpan terpisah dan bukan cache sekali buang.
- **Bukti dan kandidat tetap dibedakan.** Panggilan heuristik disimpan sebagai candidate/proposed beserta provenance dan confidence. Panggilan yang belum terselesaikan belum diinventarisasi lengkap; edge yang tidak ada bukan bukti ketiadaan.
- **AI mengusulkan, manusia mengonfirmasi.** Kandidat logika bisnis baru menjadi otoritatif setelah ditinjau manusia.
- **Berlapis, multi-bahasa.** Backend tree-sitter dalam proses mencakup Rust, TypeScript, Python, Go, Java, C, C++, Swift, C#, Ruby, PHP, Kotlin, ditambah sidecar analyzer Dart; overlay SCIP/LSP *opsional* menambah edge call/reference yang presisi.

> Graphity **bukan** sekadar grep yang lebih cepat. Ia adalah lapisan di atas retrieval: keselarasan maksud, ketertelusuran, serta drift dokumen/kode.

### Status ingest kode dan klaim saat ini

Jalur ingest workspace Graphity juga memindai file kode yang didukung menjadi simbol struktural per sumber. Rujukan eksplisit di dokumen terindeks dapat diselesaikan ke simbol tersebut; kecocokan ganda tetap ambigu. Ekstraksi kode memakai tree-sitter dan tidak menjalankan kode yang diindeks. Jalur ini belum menyediakan resolusi call/import tingkat kode yang lengkap.

Rekaman resolver dan ingest semantik dapat membawa bukti klaim milik sumber. Menghapus file pendukung hanya membatalkan buktinya sendiri; sumber lain tetap dapat mendukung klaim yang sama. Nilai sebanding yang bertentangan menjadi kandidat kontradiksi, dan tinjauan eksplisit bukan hasil tes yang lulus. API rekonsiliasi bersifat internal; dukungan query CLI dan MCP untuknya belum tersedia.

Lihat [workspace bukti offline](webui/README.md) dan [audit desain beserta batasan yang tersisa](docs/design-review-2026-09-26.md). Semantik Java dijelaskan di [docs/java-semantics.md](docs/java-semantics.md).

## Sorotan

- 🔎 **`search`** — retrieval hibrida: skor struktural plus lapisan teks penuh BM25 atas isi kode, komentar dokumen, dan isi markdown; dwibahasa (bigram CJK), dengan cuplikan sumber pada setiap hasil.
- 📋 **`check`** — deteksi drift dokumen→kode: referensi dokumen yang usang, requirement yatim dengan **saran implementasi dari graf**, tautan deklarasi yang putus, tes tertaut yang hilang.
- 🧭 **`trace`** — endpoint → relasi hilir yang terindeks, termasuk kandidat dan pemotongan eksplisit.
- 💥 **`impact`** — requirement, dokumen, dan tes mana yang terdampak oleh sebuah git diff.
- 🪦 **`dead-code`** — simbol yang tak terjangkau dari entry point mana pun, dengan alasan dan confidence (tidak pernah menghapus otomatis).
- 🧪 **`facts` / `purity` / `constants` / `contract`** — sinyal perilaku statis untuk refactoring dan porting, dengan batas semantik yang eksplisit.
- 🧠 **`propose` / `candidate` / `logic`** — paket bukti logika bisnis AI dan alur tinjauan manusia.
- 🔁 **`port-coverage` / `graph-equiv`** — membandingkan nama dan struktur sumber/target; bukan pemeriksaan kesetaraan perilaku.
- 📊 **`dashboard`** — satu panel HTML offline mandiri, tanpa server dan tanpa CDN.
- 🔌 **Server MCP** — mengekspos graf ke agen AI lewat Model Context Protocol; kandidat tidak berubah menjadi fakta di batas protokol.
- 🧩 **`install` / `watch`** — mengonfigurasi Cursor, Claude Code, dan Codex untuk MCP, lalu menjaga graf tetap segar.

## Instalasi

### Instal cepat (Linux dan macOS)

```bash
curl -fsSL https://raw.githubusercontent.com/semanggilab/graphity/main/scripts/install.sh | sh
```

Skrip mengunduh arsip rilis terbaru untuk platform Anda (Linux x86_64 atau aarch64, macOS universal), memverifikasi checksum SHA-256, mengekstraknya ke `~/.local/opt/graphity/<versi>/`, lalu menautkan `graphity` dan `graphity-mcp` ke `~/.local/bin`. Tidak perlu akses root dan tidak pernah mengubah profil shell; jika `~/.local/bin` belum ada di `PATH`, skrip mencetak baris yang perlu ditambahkan. Data runtime tetap di `~/.graphity`, di luar direktori instalasi. Windows tidak didukung.

Pilih versi tertentu, atau ubah lokasi, lewat argumen dan variabel lingkungan:

```bash
curl -fsSL https://raw.githubusercontent.com/semanggilab/graphity/main/scripts/install.sh | sh -s -- v1.0.0
curl -fsSL https://raw.githubusercontent.com/semanggilab/graphity/main/scripts/install.sh | GRAPHITY_INSTALL_DIR=/opt/graphity GRAPHITY_BIN_DIR=/usr/local/bin sh
```

Variabel yang didukung: `GRAPHITY_VERSION`, `GRAPHITY_INSTALL_DIR`, `GRAPHITY_BIN_DIR`, dan `GRAPHITY_REPO`. `graphity` yang sudah ada di direktori bin dan tidak dibuat oleh installer ini tidak akan diganti kecuali Anda menetapkan `GRAPHITY_FORCE=1`. Baca [skrip installer](scripts/install.sh) sebelum menyalurkannya ke shell, atau unduh arsip rilis beserta berkas `.sha256` dari [GitHub Releases](https://github.com/semanggilab/graphity/releases) lalu verifikasi sendiri.

Untuk menghapus binary yang terpasang, jalankan `graphity uninstall` (hanya menampilkan rencana), lalu `graphity uninstall --yes`. Perintah ini menghapus semua versi di direktori instalasi serta link `graphity` / `graphity-mcp` yang menunjuk ke sana. Binary asing, data runtime `~/.graphity`, direktori `.graphity/` per repositori, dan skill agen yang terpasang tidak disentuh. Gunakan `--install-dir` dan `--bin-dir` (atau `GRAPHITY_INSTALL_DIR` / `GRAPHITY_BIN_DIR`) untuk layout kustom.

### Build dari kode sumber

Graphity adalah workspace Rust (`rust-toolchain.toml` mengunci toolchain):

```bash
git clone git@github.com:semanggilab/graphity.git
cd graphity

# Pasang CLI (`graphity`) dan server MCP (`graphity-mcp`).
# `--locked` mengikuti Cargo.lock yang di-commit agar build dapat direproduksi.
cargo install --locked --path crates/graphity-cli
cargo install --locked --path crates/graphity-mcp   # opsional, untuk agen AI

# …atau cukup build biner ke target/release/
cargo build --release
```

## Mulai cepat (alur repositori warisan)

Lihat [indeks dokumentasi](docs/README.md) untuk seluruh panduan. Setelah v1.0.0 dirilis, contoh instalasi yang dipin di atas dapat digunakan.

Pasang skill untuk Codex, Claude Code, Kilo Code dan OpenCode dengan `graphity install --skill --location global`. Pilih target dengan `--agent codex,claude,kilo,opencode,agents`, gunakan `--location local` untuk proyek, dan `--dry-run` untuk memeriksa tujuan. Target `agents` memakai `.agents/skills/graphity` di proyek atau home. Skill memakai CLI secara default dan dapat menggunakan server MCP yang dikonfigurasi. Skill yang telah dikustomisasi dipertahankan.

Untuk memasang lewat MCP, jalankan `graphity-mcp --graphity` dengan `GRAPHITY_MCP_ALLOW_SKILL_INSTALL=1`, lalu panggil `install_skill` dengan `{"agent":"agents"}`. Tambahkan `"dry_run":true` untuk melihat tujuan pada home pengguna server. Lihat [panduan MCP](docs/graphity-mcp.md).

```bash
cd /path/to/your/repo

graphity init                      # membuat .graphity.yaml + .graphity/graph.db
graphity index                     # mengindeks dokumen + kode ke dalam graf
graphity install --agent cursor,claude # menulis konfigurasi MCP lokal untuk agen
graphity watch                     # mengindeks ulang saat file berubah

graphity search "parse sql tables" # hasil berperingkat berbasis bukti
graphity dead-code                 # simbol tak terjangkau, beserta alasan
graphity trace UserController      # rantai hilir lengkap sebuah endpoint
```

Data graf mode repositori berada di `.graphity/`. Direktori ini juga dapat berisi deklarasi dan kandidat yang perlu disimpan terpisah. `graphity install` dapat menulis berkas konfigurasi agen seperti `.cursor/mcp.json` atau `.mcp.json`, tetapi tidak pernah memodifikasi file sumber Anda.

## Onboarding workspace Graphity (Beta)

Bangun biner (`cargo build --locked -p graphity-cli`), lalu buat registri di luar direktori sumber Anda. `$GRAPHITY_HOME` default-nya `~/.graphity` dan harus privat bagi pengguna saat ini:

```sh
graphity workspace create my-workspace
graphity project add --workspace my-workspace my-project
graphity source add --workspace my-workspace --project my-project \
  --name docs --path /absolute/path/to/docs --kind documentation
graphity ingest --workspace my-workspace --source docs --mode structural
graphity query --workspace my-workspace --verify-freshness "search terms"
```

Hilangkan `--project` saat menambah sumber agar sumber itu dibagikan di seluruh workspace. Jenis sumber yang didukung: `documentation`, `code`, dan `mixed` (default). Query melaporkan cakupan parsial bila pemeriksaan kesegaran terbatas tidak dapat memeriksa sumber sepenuhnya. Worker model bersifat opsional dan tidak dipanggil oleh contoh ini.

### Ingest

PDF, DOCX, PPTX dan XLSX diindeks dengan penanda halaman, paragraf, slide, tabel atau lembar sesuai format. PDF hasil pindai memerlukan worker OCR yang dikonfigurasi secara eksplisit. Gambar, audio dan video menghasilkan fakta header secara default. Analisis isi memerlukan worker media, persetujuan `--media-consent`, dan mode non-struktural. Transkripsi video tidak menganalisis frame. Lihat [dukungan dokumen dan media](docs/graphity-office-media.md) untuk batas dan cakupan.

`graphity ingest --workspace <ws> --source <source> [--json]` mengindeks secara inkremental dokumen teks dan terstruktur (Markdown, teks, HTML, JSON, YAML, TOML, XML, SQL) dari sumber yang terdaftar. Graf berada di bawah `~/.graphity/`, tidak pernah di dalam repositori yang diindeks. Menjalankan ulang tanpa perubahan tidak mengekstrak apa pun dan tidak menerbitkan generasi baru. Symlink tidak diikuti, file terlalu besar dilewati, dan file yang berubah di antara pemindaian dan ekstraksi tetap stale dan dicoba ulang.

`--mode structural|semantic|adaptive|deep` (default `adaptive`) mengatur pemakaian model: `structural` tidak pernah memanggil model; `adaptive` hanya mengirim section berbentuk prosa; `deep` menjalankan dua pass independen dan menyimpan yang dikonfirmasi keduanya. `--max-calls N` adalah anggaran model per eksekusi: bila habis, section tersisa dilaporkan `deferred`, file tetap stale, dan proses keluar dengan kode non-nol (`"partial": true` pada `--json`).

Ekstraksi semantik opsional: `--semantic-worker /abs/path --worker-arg ...` menjalankan worker lokal (prompt lewat stdin, JSON lewat stdout; environment kosong, timeout keras, batas output). Hasilnya berupa kandidat `Concept` yang berdasar, bukan fakta. Worker yang dinyatakan `--worker-external` ditolak kecuali `--allow-external` diberikan. Graphify belum diaudit, sehingga hanya worker perintah generik yang didukung.

### Query

`graphity query --workspace <ws> [--project <project>] [--source <source>] [--limit N] [--max-depth N] [--cursor <cursor>] [--verify-freshness] <query>` mencari di workspace terdaftar dan menghasilkan JSON. Filter proyek dan sumber saling beririsan; sumber bersama ikut disertakan kecuali dikecualikan oleh filter sumber. Hasil dan traversal dibatasi, ID bukti difilter menurut cakupan, dan cursor terikat pada cakupan query serta generasi graf. Layanan yang sama tersedia lewat tool MCP `query_graph` saat menjalankan `graphity-mcp --graphity`; mode itu mengecualikan tool lama yang terikat repositori.

Secara default kesegaran adalah `unknown` (atau `stale` bila perubahan terdeteksi), hasil bersifat parsial, dan CLI keluar dengan kode 4. Aktifkan `--verify-freshness` (MCP: `verify_freshness: true`) untuk membandingkan hash file sumber dengan manifes terindeks, dengan batas 1.000 file, 16 MiB total, 2 MiB per file, dan 10.000 entri direktori di paling banyak delapan sumber; tanpa ekstraksi dan tanpa memanggil model. Hasil `current` menggambarkan isi file pada saat diamati, bukan kelengkapan semantik atau bukti klaim maupun tes apa pun.

Pembaruan MCP Graphity dinonaktifkan secara default. Untuk mengizinkan pembaruan struktural workspace tertentu, jalankan server dengan `GRAPHITY_MCP_ALLOW_WRITE=1` dan `GRAPHITY_MCP_WRITE_WORKSPACES` berisi daftar UUID workspace dipisah koma. `update_graph` tidak memanggil worker semantik dan melaporkan kegagalan per sumber serta cakupan parsial.

### Backup dan pemulihan workspace

Dengan penulis dihentikan bila memungkinkan, jalankan `graphity backup --workspace <ws> <direktori-bundle-baru>` untuk mengambil snapshot metadata registri dan graf workspace itu, termasuk deklarasi dan data WAL yang sudah di-commit. Tujuan tidak boleh sudah ada; dibuat dengan izin khusus pemilik. Backup tidak menyertakan file sumber dan workspace lain. Perlakukan bundle sebagai data sensitif: izin file tidak mengenkripsi.

Jalankan `graphity restore <direktori-bundle> <direktori-home-baru>` untuk memulihkan ke lokasi terpisah yang belum ada. Restore memvalidasi checksum, integritas SQLite, foreign key, dan identitas workspace sebelum menyalin. Checksum mendeteksi perubahan tidak sengaja, bukan mengautentikasi bundle dari sumber tak tepercaya. Setel `GRAPHITY_HOME` ke direktori hasil pemulihan, periksa path sumber dan kesegaran, baru gunakan. Tidak ada perintah yang menimpa direktori yang ada atau menukar workspace asli secara otomatis. Backup/restore saat ini menerima skema graf lengkap versi 7 sampai 11. Simpan backup terverifikasi sampai peningkatan versi diterima.

## Referensi perintah

Jalankan `graphity --help` (atau `graphity <perintah> --help`) untuk daftar lengkap yang otoritatif.

| Area | Perintah | Fungsi |
| --- | --- | --- |
| **Setup** | `init`, `index`, `install`, `watch` | Membuat workspace; mengindeks dokumen + kode; mengonfigurasi agen; menyegarkan graf |
| **Navigasi** | `search`, `trace`, `graph`, `context`, `slice` | Mencari kode, mengikuti rantai, merender graf, membuat paket konteks |
| **Ikhtisar** | `dashboard`, `features`, `stats` | Panel HTML offline; klaster area fungsional; buku besar perintah |
| **Dampak perubahan** | `impact`, `graph-diff`, `select-tests` | Dampak sebuah diff; bandingkan snapshot graf; tes yang perlu dijalankan |
| **Kualitas** | `dead-code`, `similar`, `check`, `questions` | Kode mati, klaster duplikat, pemeriksaan konsistensi, pertanyaan terbuka |
| **Fakta perilaku** | `facts`, `purity`, `constants`, `contract` | Branch/return/nullability, sensus purity, katalog literal, kontrak data |
| **Maksud bisnis** | `propose`, `candidate`, `logic`, `business-doc`, `connect` | Membuat/meninjau kandidat logika bisnis; merender dokumen terkonfirmasi |
| **Porting** | `port-coverage`, `route-coverage`, `graph-equiv`, `feature-pack`, `schema-index` | Membandingkan inventaris dan struktur (bukan kesetaraan perilaku) |

> Perintah baca-saja tidak pernah mengubah sumber Anda. `dead-code`, `similar`, `select-tests`, dll. hanya **melaporkan**.

## Dukungan bahasa

| Tingkat | Mekanisme | Bahasa |
| --- | --- | --- |
| Luas (default) | **tree-sitter** dalam proses | Rust, TypeScript, Python, Go, Java, C, C++, Swift, C#, Ruby, PHP, Kotlin |
| Dart | **Sidecar analyzer** bawaan | Dart |
| Dokumen | Markdown / RST / AsciiDoc / requirement / ADR | `.md`, `.mdx`, `.rst`, `.adoc` |

Pilih bahasa di `.graphity.yaml` (selektor `languages:`) lalu jalankan ulang `graphity index`.

### Overlay presisi opsional (SCIP)

Untuk edge `Calls`/`References` yang presisi, `index` otomatis memanggil SCIP indexer yang terpasang per bahasa (Rust: `rust-analyzer scip`, Go: `scip-go`, TypeScript: `scip-typescript`, Python: `scip-python`). Ini **opsional**: tanpanya Anda tetap mendapat graf struktural penuh, dan indexer yang hilang hanya menghasilkan catatan "hanya struktur" yang tidak fatal. Tentukan biner tertentu dengan `GROUNDGRAPH_SCIP_<LANG>_BIN`.

## Integrasi MCP

`graphity-mcp` adalah server [Model Context Protocol](https://modelcontextprotocol.io) melalui **stdio**:

```jsonc
{
  "mcpServers": {
    "graphity": {
      "type": "stdio",
      "command": "graphity-mcp",
      "args": ["--repo-root", "/path/to/your/repo"]
    }
  }
}
```

Server mengiklankan tujuh tool: `search_graph`, `get_subgraph`, `explain_symbol`, `impact`, `dead_code`, `context_pack`, dan `check_drift`. Untuk meninjau perubahan tracked yang belum di-commit, panggil `impact` dengan `worktree: true`. Panduan klien dan kebijakan agen: [docs/agent-mcp.md](docs/agent-mcp.md).

## Konfigurasi

`graphity init` menulis `.graphity.yaml` yang dapat Anda sunting:

```yaml
storage:
  path: .graphity/graph.db   # cache graf (dapat dibangun ulang)
docs:
  paths: [docs, specs, adr]
  include: ["**/*.md", "**/*.mdx", "**/*.rst", "**/*.adoc"]
languages:                      # selektor bahasa kanonis
  - id: rust
    paths: [crates]
enrichment:
  scip: true
  analyzer: true
```

## Cara kerja

```
crates/
├── graphity-core      # model domain graf: node, edge, bukti, id
├── graphity-store     # store SQLite + migrasi
├── graphity-engine    # indexer, scanner, pencarian, analisis
├── graphity-lang-dart # dukungan bahasa Dart
├── graphity-cli       # CLI `graphity`
└── graphity-mcp       # server `graphity-mcp`
```

`index` menjalankan pass struktural (tree-sitter / Dart) lebih dulu, lalu overlay SCIP opsional mengikat edge presisi ke simbol yang sudah ada.

## Pengembangan

Indeks dokumentasi: [`docs/README.md`](docs/README.md).

```bash
cargo fmt --all -- --check
cargo check --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

- Toolchain dikunci di [`rust-toolchain.toml`](rust-toolchain.toml).
- **Test-driven:** perilaku baru dimulai dari tes yang gagal, lalu kode minimal agar lulus.
- Penerimaan dinilai dari **keluaran perintah nyata**, bukan prosa.
- Pengembangan memakai satu trunk (`main`); tanpa PR/MR atau branch fitur.

## Berkontribusi

Kontribusi diterima — lihat [CONTRIBUTING.md](CONTRIBUTING.md). Pertahankan kebijakan nol warning dan tulis tes yang gagal terlebih dahulu.

## Kredit dan upstream

Graphity dibangun di atas **[GroundGraph](https://github.com/kyanosq/groundgraph)** oleh The GroundGraph Authors, yang menyediakan fondasi graf Rust: model graf inti, store SQLite, indexer tree-sitter, pencarian, server MCP, dan sebagian besar CLI. Konsep ekstraksi semantik berasal dari Graphify (tidak ada kode Graphify yang disertakan). Graphity memperluasnya dengan model workspace/proyek/sumber, ingest per sumber, ekstraksi dokumen dan semantik, serta rekonsiliasi yang mengutamakan provenance. Terima kasih kepada para penulis GroundGraph; hak cipta dan pemberitahuan lisensi upstream dipertahankan (lihat `LICENSE-MIT`, `LICENSE-APACHE`). Perubahan upstream dilacak lewat remote `upstream` yang hanya-fetch. Graphity adalah proyek independen dan tidak didukung/diendorse oleh penulis GroundGraph.

## Lisensi

Dilisensikan di bawah salah satu dari (sama dengan GroundGraph):

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- Lisensi MIT ([LICENSE-MIT](LICENSE-MIT))

sesuai pilihan Anda. Kecuali Anda menyatakan lain secara eksplisit, setiap kontribusi yang sengaja diajukan untuk disertakan dalam karya ini, sebagaimana didefinisikan dalam lisensi Apache-2.0, dilisensikan ganda seperti di atas tanpa syarat tambahan apa pun.

### Gerbang tinjauan migrasi

Gunakan [alur kerja migrasi](docs/migration-workflow.md) untuk menyiapkan paket kerja yang terkunci ke sumber, mencatat pemetaan banyak-ke-banyak, dan memeriksa bukti regresi terkini. `port-coverage` dan `graph-equiv` hanyalah alat inventaris, bukan gerbang penerimaan.

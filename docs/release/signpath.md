# SignPath Foundation: ឯកសារដាក់ពាក្យពេញលេញ

សម្រាប់ម្ចាស់ (GoldenIQ)។ បើកអានផ្ទាល់លើគេហទំព័រផ្លូវការថ្ងៃ **2026-12-11**៖ form https://signpath.org/apply និងលក្ខខណ្ឌ https://signpath.org/terms (ទាំងពីរមិនប្រែប្រួលពីការអានលើកមុន 2026-11-14)។ គេហទំព័រ GDM៖ repo `Code\Web\Nextjs\Galaxy Download Manage WEB v1.0`។

SignPath Foundation ផ្តល់ certificate Authenticode **ឥតគិតថ្លៃ** សម្រាប់ Windows (certificate ចេញក្នុងឈ្មោះ "SignPath Foundation")។ វាមិនគ្របដណ្តប់ macOS ឬ Linux ទេ (មើលផ្នែក ៦)។

## ១. ស្ថានភាពពិតថ្ងៃ 2026-12-11

| រឿង | ស្ថានភាព |
|---|---|
| Release `v1.0.0` សាធារណៈ | ✅ 2026-11-15, ឯកសារ 25 ទាំងអស់ upload ដោយ `github-actions[bot]` (`release.yml`) |
| គេហទំព័រ | ✅ `/`, `/download`, `/privacy`, `/code-signing-policy` ឆ្លើយ 200; ប្រយោគ SignPath មាន |
| អាជ្ញាប័ណ្ណ | ✅ RPL-1.5 (OSI approved)។ GitHub បង្ហាញ `NOASSERTION` ព្រោះឧបករណ៍រកអាជ្ញាប័ណ្ណរបស់ GitHub មិនស្គាល់ RPL-1.5 ទេ មិនមែនកំហុសទេ (ឯកសារ `LICENSE` ជាអត្ថបទ RPL 1.5 ដើម) |
| Installer បង្ហាញ privacy | ✅ `gdm-setup` មានតំណ PRIVACY.md; update check បិទបាន |
| **CI `core` លើ `main`** | ❌ បរាជ័យរាល់ថ្ងៃតាំងពី 2026-12-05 (អ្នកពិនិត្យនឹងឃើញ X ក្រហម)។ មូលហេតុ៖ (ក) `deny.toml` ខ្វះ `gdm-setup` ក្នុងបញ្ជី RPL-1.5 (**បានជួសជុលក្នុង commit នេះ**), (ខ) RustSec ថ្មី៖ serde_json (RUSTSEC-2026-0649, 0650, 0659), url `Url::origin` , cookie nonce (0594), chrono / chrono-tz unmaintained (0543, 0555) → ត្រូវ `cargo update` ឬ ignore ដែលមានហេតុផល |
| **Push ចុងក្រោយ** | ⚠️ 2026-11-15។ មាន commit 42 លើ `v2` មិនទាន់ merge ចូល `main` មិនទាន់ push |
| **2FA GitHub** | ❓ ពិនិត្យពីទីនេះមិនបាន។ ម្ចាស់ត្រូវពិនិត្យ github.com/settings/security |
| **Reputation** | ⚠️ ខ្សោយ៖ 0 star, 0 fork, 11 issue។ ទាញយក installer សរុប 39 (Windows 12, macOS 11, Linux 16), extension 5, update check (`latest.json`) 51 |

**ការប្រឹក្សា council (Codex) 2026-12-11:** ទាំងពីរយល់ស្រប៖ ដាក់ពាក្យបានក្នុងប៉ុន្មានថ្ងៃ បន្ទាប់ពីបិទចំណុចខាងក្រោម។ ចំណុចខ្សោយបំផុតគឺ reputation៖ SignPath សរសេរថា "For executable programs ... we require a certain verifiable reputation" និង "We're under no obligation to accept your project"។ ដូច្នេះ **ការបដិសេធអាចកើតមាន**, តែវាមិនគិតថ្លៃ ហើយលក្ខខណ្ឌមិនហាមដាក់ពាក្យម្តងទៀតទេ។ កុំបំប៉ោងលេខ កុំសុំ star ក្លែងក្លាយ។

## ២. មុនចុច Submit (តាមលំដាប់)

1. ជួសជុល CI ឱ្យបៃតង៖ `cargo update -p serde_json -p url -p cookie` (ឬកំណែដែល advisory ណែនាំ), សម្រេច chrono / chrono-tz, រត់ `cargo deny check` និងតេស្ត។
2. Merge `v2` ចូល `main` (`git merge`), រួចម្ចាស់ push ដោយខ្លួនឯង៖ `git push origin main`។ បើកំណែថ្មីរួចរាល់ publish `v1.1.0` ដើម្បីបង្ហាញថាគម្រោងកំពុងថែទាំ។
3. បើក 2FA លើ GitHub `goldeniq-official` (Settings → Password and authentication)។
4. ពិនិត្យថាគេហទំព័របើកបាន ហើយទំព័រ `/download` មានពាក្យ "Code signing policy"។
5. បំពេញ form ខាងក្រោម → Submit។

## ៣. ចម្លើយ form (ចម្លងដាក់ផ្ទាល់ តាមលំដាប់ក្នុង form)

| Field (form) | ចាំបាច់ | តម្លៃដែលត្រូវដាក់ |
|---|---|---|
| Project Name | ✅ | `Galaxy Download Manager` |
| Repository URL | ✅ | `https://github.com/goldeniq-official/Galaxy-Download-Manage-By-GoldenIQ-V1.0` |
| Homepage URL | ✅ | `https://gdm.goldeniq.app` |
| Download URL | | `https://gdm.goldeniq.app/download` |
| Privacy Policy URL | | `https://gdm.goldeniq.app/privacy` |
| Wikipedia URL | | (ទុកទទេ) |
| Tagline | ✅ | ខាងក្រោម |
| Category | ✅ | `Productivity` |
| Description | ✅ | ខាងក្រោម |
| Reputation | ✅ | ខាងក្រោម (ធ្វើបច្ចុប្បន្នភាពលេខថ្ងៃដាក់) |
| Maintainer Type | | `Individual maintainer(s)` |
| Build System | ✅ | `GitHub Actions` |
| First Name / Last Name | ✅ | ឈ្មោះពិតរបស់ម្ចាស់ (ជាឈ្មោះគណនី SignPath) |
| Email | ✅ | អ៊ីមែលរបស់ម្ចាស់ដែលពិនិត្យរាល់ថ្ងៃ (ការជូនដំណឹងទាំងអស់មកទីនេះ) |
| Company Name | | `GoldenIQ` ឬទុកទទេ |
| Primary Discovery Channel | ✅ | `AI / LLM tools` |
| Exact source | | `Claude` (ឬអ្វីដែលពិត) |
| ☑ Code of Conduct ... certificates are issued in SignPath Foundation's name | ✅ | គូស |
| ☐ Receive other communications | | ស្រេចចិត្ត |
| ☑ Store and process my personal data | ✅ | គូស |

ជម្រើសពេញលេញក្នុង form (ផ្ទៀងផ្ទាត់ថ្ងៃនេះ)៖ Category = Accessibility, AI Tools, Audio, Developer Tools, Educational, Gaming, Graphics, Productivity, Science, Other។ Maintainer = Independent community project, Non-profit foundation or research/educational institution, For-profit company or corporate-backed project, Individual maintainer(s), Other។ Build = GitHub Actions, GitLab CI/CD។ Discovery = Organic search, AI / LLM tools, Developer platforms, Community platforms, Social media, Events, Referral, Direct contact, Other។

**Tagline**

```
A free, open source download manager for Windows, macOS and Linux that resumes downloads and verifies every file.
```

**Description** (form សុំកុំរាយមុខងារតាមកំណែ)

```
Galaxy Download Manager (GDM) is a desktop download manager for Windows, macOS and Linux. It downloads files over several connections, resumes after network loss or a restart, and only gives a file its final name once every byte is hashed with SHA-256 and, on Windows, checked by the user's antivirus. Browser extensions for Chromium browsers and Firefox hand downloads to the app through native messaging. It is free for everyone, has no ads, no telemetry and no account, and its interface is in Khmer and English.
```

**Reputation** (ការពិតតែប៉ុណ្ណោះ; ប្តូរលេខទៅលេខថ្ងៃដាក់ពាក្យ៖ មើល API `releases/tags/vX.Y.Z` → `download_count`)

```
GDM is a young project and we want to be transparent about that. The repository was created in November 2026 and version 1.0.0 was published on 15 November 2026 as a GitHub release built entirely by GitHub Actions: https://github.com/goldeniq-official/Galaxy-Download-Manage-By-GoldenIQ-V1.0/releases/tag/v1.0.0

As of 11 December 2026 the release installers were downloaded 39 times (Windows 12, macOS 11, Linux 16), and installed copies checked for updates 51 times (the in-app update check reads latest.json from the release). Download counts are visible on the release page and through the GitHub API.

GDM has an official website in English and Khmer with a download page, a privacy policy and a code signing policy: https://gdm.goldeniq.app (https://gdm.goldeniq.app/code-signing-policy). It is one of very few desktop download managers with a full Khmer interface and is aimed first at users in Cambodia, where unsigned installers are blocked by SmartScreen and antivirus warnings. Signed releases would let these users install it safely.

The project is maintained by one developer who is author, reviewer and approver. We are happy to provide any further information.
```

បើមានភស្តុតាងពិតបន្ថែម (វីដេអូ YouTube, ប្រកាស Facebook / Telegram, អត្ថបទ, ការពិភាក្សាសហគមន៍) ដាក់តំណបន្ថែមក្នុងកថាខណ្ឌទីបី។ កុំដាក់អ្វីដែលមិនទាន់មាន។

## ៤. ក្រោយ Submit

1. ក្នុង repo គេហទំព័រ `src/content/release.ts`: `SIGNING_PROGRAM = "pending"` (Claude ធ្វើបាន ពេលម្ចាស់ប្រាប់ថាបានដាក់)។
2. រង់ចាំអ៊ីមែល SignPath។ បើទទួលយក៖ បង្កើតគណនី SignPath, បើក MFA លើ SignPath, ភ្ជាប់ GitHub (ផ្នែក ៥)។
3. Release ដំបូងដែលបានចុះហត្ថលេខា៖ `SIGNING_PROGRAM = "active"` និង `SIGNED_FROM = "<កំណែនោះ>"` ក្រោយផ្ទៀងថាឯកសារមានហត្ថលេខាពិត។
4. បើបដិសេធ៖ កុំប្រកែក (លក្ខខណ្ឌសុំដូច្នេះ)។ បន្ត release និងថែទាំជាសាធារណៈ, ប្រមូលភស្តុតាងពិត, ពិនិត្យម្តងទៀតប្រហែល ៣ ខែក្រោយ (ជាចំណុចពិនិត្យ មិនមែនលក្ខខណ្ឌធានា)។

## ៥. ក្រោយទទួលយក: ការប្ដូរ `release.yml`

លំដាប់ចុះហត្ថលេខា (ឯកសារខាងក្នុងមុន ព្រោះ Setup ផ្ទុក NSIS ហើយ NSIS ផ្ទុក exe):

1. Job build: `tauri build --no-bundle` → upload `gdm.exe` + `gdm-bridge.exe` ជា artifact → SignPath GitHub action (`signpath/github-action-submit-signing-request`) ចុះហត្ថលេខា (approve ដោយដៃ)។
2. យក exe ដែលបានចុះហត្ថលេខា → `tauri bundle` (NSIS) → ចុះហត្ថលេខា NSIS installer។ Uninstaller ដែល NSIS បង្កើតខាងក្នុង ត្រូវការ signing ពេល build (Tauri `bundle.windows.signCommand`): **ត្រូវសួរ SignPath ពេល onboarding** ថាធ្វើតាមរបៀបណា។
3. `GDM_SETUP_PAYLOAD` = NSIS ដែលបានចុះហត្ថលេខា → build `gdm-setup` → ចុះហត្ថលេខា Setup ចុងក្រោយ។
4. បន្ទាប់ពីហត្ថលេខាចុងក្រោយទើប: minisign (`.sig`, `latest.json`), `SHA256SUMS.txt`, attestation។

SignPath សម្រាប់ OSS តម្រូវ runner របស់ GitHub (មិនមែន self-hosted) ហើយ artifact ត្រូវ upload ក្នុង workflow ដដែល។ Artifact configuration ត្រូវកំណត់ ProductName "Galaxy Download Manager" និង version ជា restriction។

## ៦. ជម្រើសផ្សេង (បើ SignPath បដិសេធ) និង macOS

| ជម្រើស | តម្លៃ | ប្រើបានសម្រាប់ម្ចាស់? |
|---|---|---|
| Certum Open Source Code Signing (shop.certum.eu) | ប្រហែល €69+ / ឆ្នាំ (cloud SimplySign), ឈុតកាត €359+ (ផ្ទៀងក្នុង shop មុនបង់) | បាន បើ Certum ទទួលអ្នកស្នើពីកម្ពុជា (សួរមុន)។ សម្រាប់មនុស្សតែម្នាក់ (natural person), ត្រូវអត្តសញ្ញាណប័ណ្ណ/លិខិតឆ្លងដែន, វិក្កយបត្រទឹកភ្លើង, តំណគម្រោង។ CN = "Open Source Developer, <ឈ្មោះម្ចាស់>"។ មិនមាន reputation SmartScreen ភ្លាមៗទេ |
| Azure Artifact Signing (Trusted Signing) | ~$10 / ខែ | **មិនបាន**: public trust សម្រាប់បុគ្គលតែ USA / Canada ប៉ុណ្ណោះ |
| macOS: Apple Developer Program | $99 / ឆ្នាំ | បាន (Developer ID + notarization)។ ដាច់ដោយឡែកពី SignPath; ធ្វើពេលម្ចាស់ចង់ឱ្យ `.dmg` បើកដោយគ្មានការព្រមាន Gatekeeper |
| Linux | ឥតគិតថ្លៃ | មិនត្រូវការ certificate; minisign `.sig` និង SHA256SUMS មានរួចហើយ |

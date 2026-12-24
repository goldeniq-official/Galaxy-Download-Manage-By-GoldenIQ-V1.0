# ឧបករណ៍ចាប់ពីគេហទំព័រ (Site grabber)

[English below](#english)

ឧបករណ៍នេះរុករកគេហទំព័រមួយ ចាប់ពីទំព័រដែលអ្នកវាយ ហើយរាយឯកសារដែលត្រូវនឹងប្រភេទដែលអ្នកចង់បាន (រូបភាព វីដេអូ សំឡេង ឯកសារ ...)។ អ្នកធីកឯកសារដែលចង់បាន ហើយ GDM បន្ថែមវាទៅបញ្ជីទាញយក។ ឯកសារមិនត្រូវបានទាញទេ រហូតដល់អ្នកចុច "បន្ថែម"។

**បើក:** ម៉ឺនុយ **កិច្ចការ ▾ → ចាប់ពីគេហទំព័រ**។

## ជំហានទាំង ៤

1. **ទំព័រចាប់ផ្ដើម:** អាសយដ្ឋាន http ឬ https; គំរូ (ឯកសារទាំងអស់, រូបភាព, វីដេអូ, សំឡេង, ឯកសារការិយាល័យ, ឯកសារបង្ហាប់); ឈ្មោះចូល និងពាក្យសម្ងាត់ (បើគេហទំព័រសុំ: ផ្ញើទៅតែគេហទំព័រចាប់ផ្ដើមប៉ុណ្ណោះ, មិនរក្សាទុក); ទំព័រត្រូវជៀស។
2. **រក្សាទុកក្នុង:** ថត (ជ្រើសតាមប្រអប់ Windows), "រក្សារចនាសម្ព័ន្ធថតរបស់គេហទំព័រ", "ចាប់ផ្ដើមទាញភ្លាម" (បើមិនធីក ឯកសារត្រូវបានបន្ថែមដោយផ្អាក)។
3. **ការរុករក:** ជម្រៅលើគេហទំព័រនេះ (លំនាំដើម 3) និងលើគេហទំព័រផ្សេង (លំនាំដើម 0), គេហទំព័រផ្សេងដែលអនុញ្ញាត, subdomain, កុំរុករកថតមេ (លំនាំដើម បើក), path ដែលចង់/មិនចង់, គោរព robots.txt (លំនាំដើម បើក), រក link ក្នុង JavaScript (លំនាំដើម បិទ), វិនាទីរវាងទំព័រ (លំនាំដើម 1)។
4. **ប្រភេទឯកសារ:** ឧ. `*.jpg, *.png`; លាក់ឯកសារស្ទួន (ឈ្មោះដូចគ្នា)។

បន្ទាប់មក GDM បង្ហាញដំណើរការ (ចុច **ឈប់** បានគ្រប់ពេល) ហើយបង្ហាញឯកសារដែលរកឃើញជាមួយប្រអប់ធីក។

## សុវត្ថិភាព

- **អានតែប៉ុណ្ណោះ:** ឧបករណ៍ប្រើ GET តែប៉ុណ្ណោះ មិនបំពេញ ឬផ្ញើ form ទេ។ Link ដែលមាន logout, sign out, delete, remove ឬ unsubscribe មិនត្រូវបានបើកឡើយ (ក៏ពិនិត្យពេល redirect ដែរ)។
- **Script:** តាមលំនាំដើម ទំព័រត្រូវបានអានជាអត្ថបទ។ "រក link ក្នុង JavaScript" គ្រាន់តែរកអាសយដ្ឋានដែលសរសេរត្រង់ៗក្នុង script (គ្មានអ្វីដំណើរការ)។ **"ដំណើរការ JavaScript លើទំព័រនីមួយៗ"** (ដូច IDM "Process Javascript", បិទលំនាំដើម) ដំណើរការ script របស់ទំព័រក្នុង browser បិទជិតរបស់ GDM ផ្ទាល់: គ្មានបណ្ដាញ (សំណើគ្រប់យ៉ាងត្រូវ GDM ឆ្លើយ: ទំព័រដែលបានទាញរួច ឬ 403), គ្មាន login, គ្មាន window/download/permission; យកតែ link នៅលើគេហទំព័រចាប់ផ្ដើម ហើយវានៅតែឆ្លងច្បាប់ខាងលើទាំងអស់។ ទំព័រដែលជាប់គាំង ត្រូវបោះបង់ក្នុង 10 វិនាទី; បរាជ័យ 3 ដងជាប់គ្នា ⇒ ឈប់ដំណើរការ script សម្រាប់ការរុករកនោះ។ ច្បាប់ចម្លងក្រៅបណ្ដាញនៅតែជាទំព័រដើម។
- **បណ្ដាញក្នុង:** link ទៅអាសយដ្ឋានក្នុង (192.168.x, 10.x, ...) ត្រូវរំលង លើកលែងតែ host ដែលអ្នកវាយខ្លួនឯង។ គេហទំព័រផ្សេងត្រូវរំលង លើកលែងតែវានៅក្នុងបញ្ជី "គេហទំព័រផ្សេងដែលអនុញ្ញាត"។
- **ដែនកំណត់ (ការពារអន្ទាក់ crawler):** 1 000 ទំព័រ (អតិបរមា 5 000), 5 000 សំណើ, ទំព័រ 100 MB សរុប (2 MB ក្នុងមួយទំព័រ), 15 នាទី, 50 000 អាសយដ្ឋាន, 50 កំណែ query ក្នុងមួយ path, path ដែលដដែលម្ដងហើយម្ដងទៀត (≥ 3 ដង) ត្រូវរំលង, មួយទំព័រក្នុងមួយវិនាទីក្នុងមួយគេហទំព័រ (ឬយឺតជាងនេះ បើ robots.txt សុំ)។
- **ថត:** ពេល "រក្សារចនាសម្ព័ន្ធ" ឈ្មោះថតនីមួយៗត្រូវបានសម្អាត (`..`, `:`, `\`, ឈ្មោះ CON ...) ហើយ junction/symbolic link ក្នុងថតត្រូវបដិសេធ ដូច្នេះគ្មានឯកសារណាត្រូវសរសេរក្រៅថតដែលអ្នកជ្រើសឡើយ។

## ទំហំឯកសារ

ជំហានទី ៤ មាន **ទំហំឯកសារតិចបំផុត (KB)** និង **ទំហំឯកសារធំបំផុត (MB)** (0 = គ្មាន)។ GDM សួរម៉ាស៊ីនមេពីទំហំ (សុំតែបៃទី ១) មុនរាយឯកសារ; ឯកសារដែលម៉ាស៊ីនមេមិនប្រាប់ទំហំ នៅតែត្រូវបានរាយ។ **«រកឯកសារតែលើគេហទំព័រនេះ»** រំលងឯកសារដែលនៅលើ host ផ្សេង។

## Project (រក្សាទុក បើកម្ដងទៀត)

- វាយ **ឈ្មោះគម្រោង** នៅជំហានទី ១ ⇒ ការកំណត់ និងបញ្ជីឯកសារ (ព្រមទាំងការធីក) ត្រូវបានរក្សាទុក។ Project បង្ហាញនៅរបារខាងឆ្វេង ក្រោម **គម្រោងចាប់ពីគេហទំព័រ**។
- ចុចស្ដាំលើ project: **បើក** (បញ្ជីដដែល; **រុករកម្ដងទៀត** រកឯកសារថ្មី ដោយរក្សាការធីកចាស់), **កំណត់ពេល…**, **លុបគម្រោង** (ការទាញយករបស់វានៅដដែល)។
- ឯកសារដែលបានបញ្ចូលរួច មិនត្រូវបានបញ្ចូលម្ដងទៀតទេ។
- ពាក្យសម្ងាត់មិនត្រូវបានរក្សាក្នុង project ទេ: ធីក **ចងចាំ login នេះ** ⇒ វាត្រូវបានរក្សាក្នុង login គេហទំព័ររបស់ GDM (Windows Credential Manager)។ Login ដែលវាយ (មិនចងចាំ) ក៏ទៅជាមួយឯកសារដែលវារកឃើញ (តែគេហទំព័រដដែល, ក្នុង memory)។
- **Login នៅលើទំព័ររបស់គេហទំព័រជាមុនសិន** (ដូច IDM "Enter login and password manually"): ក្រោយជំហាន ៤ GDM បើកផ្ទាំង browser ផ្ទាល់ខ្លួន (InPrivate ទទេ, ចំណងជើងបង្ហាញគេហទំព័រ) នៅទំព័រ login (គេហទំព័រដដែលនឹងទំព័រចាប់ផ្ដើម)។ Login នៅទីនោះ រួចចុច **បន្ត**: cookie (HttpOnly ផង) និង User-Agent របស់វាទៅតែ origin នៃទំព័រចាប់ផ្ដើម សម្រាប់ការរុករក និងឯកសារដែលវារកឃើញ; មិនរក្សាទុកទេ ហើយផ្ទាំង និងថតរបស់វាត្រូវលុប។ ការរុករកតាមកាលវិភាគ មិនបើកផ្ទាំងទេ (ប្រើតែ login ដែលបានចងចាំ)។

## កាលវិភាគ (ដូច IDM)

**កំណត់ពេល…** បង្កើតជួរផ្ទាល់របស់ project (សាកឯកសារនីមួយៗ ២ ដង ដូច IDM) ហើយបើកវាក្នុងកម្មវិធីកែជួរ: ម៉ោងចាប់ផ្ដើម/ឈប់ ថ្ងៃ ធ្វើសមកាលកម្មរៀងរាល់ N នាទី និងសកម្មភាពពេលចប់។ **«អ្វីដែលការចាប់ផ្ដើមជួរនេះធ្វើមុនគេ»**:
- រុករកគេហទំព័រ រួចទាញយកឯកសារថ្មីផងដែរ (លំនាំដើម);
- រុករកគេហទំព័រតែប៉ុណ្ណោះ (ឯកសារថ្មីត្រូវបានរាយ មិនទាញយក);
- ទាញយកតែឯកសារដែលបានធីក (មិនរុករក)។

ចុច **ឈប់ជួរ** ពេលកំពុងរុករក ⇒ ការរុករកឈប់។ បើរុករកមិនបាន (គេហទំព័រ login ឬថត) GDM ប្រាប់ ហើយឯកសារដែលបានធីកនៅតែទាញយក។

## ច្បាប់ចម្លងសម្រាប់មើលក្រៅបណ្ដាញ

ជំហានទី ២: **រក្សាទុកទំព័រផងដែរ ដោយប្តូរ link ទៅឯកសារក្នុងកុំព្យូទ័រ** (ត្រូវការ «រក្សារចនាសម្ព័ន្ធថត»)។
- ទំព័រដែលបានរុករកត្រូវបានរក្សាទុកភ្លាមៗ នៅជាមួយឯកសាររបស់វា (`index.html`, `about.html` ...)។ Link ទៅទំព័រផ្សេងប្រើបានភ្លាម; link ទៅឯកសារប្តូរទៅជាឯកសារក្នុងកុំព្យូទ័រ ពេលវាទាញយករួច (មុនសកម្មភាពពេលជួរចប់ ឧ. បិទកុំព្យូទ័រ)។
- Link ទៅគេហទំព័រផ្សេង នៅតែជាអាសយដ្ឋានលើអ៊ីនធឺណិត។ Stylesheet ដែលបានទាញយក ត្រូវដាក់ចូលក្នុងទំព័រ។
- **សុវត្ថិភាព:** script, iframe, plugin, កម្មវិធីព្រឹត្តិការណ៍ (`on...`) និងអ្វីទាំងអស់ដែលនឹងផ្ទុកពីអ៊ីនធឺណិត ឬពីកុំព្យូទ័រផ្សេង (`file://`, `\\server`) ត្រូវដកចេញ; ទំព័រមាន CSP និង Mark of the Web។
- ឯកសារដែលមានស្រាប់ក្នុងថតនោះ ហើយមិនមែនជាទំព័រដែល GDM បានរក្សាទុក មិនត្រូវសរសេរជាន់ទេ (ទំព័រទទួលឈ្មោះ `name_2.html`)។
- **ទំព័រមិនមែន UTF-8** (Shift_JIS, GBK, Big5, EUC-KR, windows-1251, ISO-8859-…) អានតាម charset ដែល server ឬ `<meta>` បានប្រាប់ ដូច browser; ច្បាប់ចម្លងត្រូវរក្សាទុកជា UTF-8។

## អ្វីដែលមិនទាន់មាន (កំណែនេះ)

Login Digest សម្រាប់ការរុករក (ការទាញយកមាន), login ដែលបើក popup (OAuth popup), script ខាងក្រៅ និង XHR ពេលដំណើរការ JavaScript។ (កត់ក្នុង `docs/decisions.md`)

---

<a id="english"></a>
# Site grabber (English)

The site grabber explores a website from the page you type and lists the files that match the types you want (images, video, audio, documents ...). You tick the ones you want and GDM adds them to the download list. Nothing is downloaded until you press **Add**.

**Open it:** **Tasks ▾ → Run site grabber**.

## The 4 steps

1. **Start page:** an http or https address; a template (all files, images, video, audio, documents, archives); login name and password (only if the site asks: sent to the start page's own site only, never stored); pages to avoid.
2. **Save to:** the folder (chosen in the Windows folder dialog), "Keep the site's folder structure", "Start downloading right away" (otherwise the files are added paused).
3. **Explore:** depth on this site (default 3) and on other sites (default 0), other sites allowed, subdomains, do not explore parent folders (default on), only/never these paths, respect robots.txt (default on), look for links in JavaScript (default off), seconds between pages (default 1).
4. **File types:** e.g. `*.jpg, *.png`; hide duplicates (same name).

GDM then shows its progress (press **Stop** at any time) and the files it found, with check boxes.

## Safety

- **Read only:** GET requests only; forms are never filled or sent. Links containing logout, sign out, delete, remove or unsubscribe are never opened (redirects are checked too).
- **Scripts:** by default pages are read as text. "Look for links in JavaScript" only picks up addresses written literally in the script text (nothing runs). **"Run JavaScript on each page"** (IDM "Process Javascript", off by default) runs a page's scripts in a closed browser of GDM's own: no network (GDM answers every request: the page it already fetched, or 403), no login, no windows, downloads or permissions; only links on the start site are taken, and they still meet every rule above. A page that hangs is given up after 10 seconds; 3 failures in a row and the rest of the exploration runs no scripts. The offline copy stays the page as fetched.
- **Local network:** links to private addresses (192.168.x, 10.x, ...) are skipped, except the host you typed yourself. Other sites are skipped unless they are in "Other sites allowed".
- **Limits (crawler traps):** 1 000 pages (5 000 maximum), 5 000 requests, 100 MB of pages in total (2 MB per page), 15 minutes, 50 000 addresses, 50 query variants per path, repeated path segments (3 times or more) skipped, one page per second per site (slower if robots.txt asks).
- **Folders:** with "Keep the site's folder structure" every folder name is cleaned (`..`, `:`, `\`, names like CON ...) and junctions or symbolic links in the tree are refused, so nothing is written outside the folder you chose.

## File size

Step 4 has **Minimum file size (KB)** and **Maximum file size (MB)** (0 = none). GDM asks the server for the size (only the first byte) before it lists a file; a file whose server gives no size is still listed. **Search files on this site only** skips files on other hosts.

## Projects (save and reopen)

- Type a **Project name** in step 1: the settings and the file list (with its ticks) are saved. The project shows in the left rail under **Grabber projects**.
- Right-click a project: **Open** (the same list; **Explore again** finds new files and keeps your ticks), **Schedule…**, **Delete project** (its downloads stay).
- A file already added is never added twice.
- Passwords are never stored in a project: tick **Remember this login** to keep it in GDM's site logins (Windows Credential Manager). A login typed (not remembered) also goes with the files it finds (same site only, in memory).
- **Log in on the site's own page first** (IDM "Enter login and password manually"): after step 4, GDM opens a browser window of its own (an empty InPrivate profile; its title shows the site) at the login page (the start page's own site). Log in there, then press **Continue**: its cookies (HttpOnly too) and User-Agent go to the start page's origin only, for the exploration and the files it finds; nothing is saved, and the window and its folder are deleted. A scheduled exploration never opens the window (it uses a remembered login only).

## Schedule (as in IDM)

**Schedule…** makes the project's own queue (two tries per file, as in IDM) and opens it in the queue editor: start and stop time, days, synchronise every N minutes, and the action when done. **What a start of this queue does first**:
- explore the site, then download the new files too (default);
- explore the site only (new files are listed, not downloaded);
- download the ticked files only (no exploring).

**Stop queue** while it explores stops the exploring. If exploring fails (the site, its login or its folder), GDM says so and the ticked files still download.

## Offline copy

Step 2: **Save the pages too, with links made local (offline browsing)** (needs "Keep the site's folder structure").
- The pages explored are saved at once, next to their files (`index.html`, `about.html`...). Links between pages work at once; a link to a file points to it on disk once it is downloaded (before a queue's action when done, such as shutdown).
- Links to other sites stay web addresses. A stylesheet that was downloaded is put into the page.
- **Safety:** scripts, frames, plugins, event handlers (`on...`) and anything that would load from the Internet or from another computer (`file://`, `\\server`) are left out; pages carry a CSP and the Mark of the Web.
- A file already in that folder that is not a page GDM saved is never overwritten (the page is saved as `name_2.html`).
- **Pages not in UTF-8** (Shift_JIS, GBK, Big5, EUC-KR, windows-1251, ISO-8859-…) are read in the charset the server or a `<meta>` names, as a browser reads them; the copy is saved in UTF-8.

## Not in this version

Digest logins while exploring (downloads have them), logins that open a popup (OAuth popups), external scripts and XHR while running JavaScript. (Recorded in `docs/decisions.md`.)

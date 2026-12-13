![Purify stereo](docs/cover.png)

# Purify stereo

صوت مايك ستيريو حقيقي على 510 كيلو لديسكورد فونكس (Discord Phoenix)، مع منيو تحكم داخل الديسكورد.

## التحميل

| | لمين | الملف |
|---|---|---|
| **البرنامج الجاهز** | تبي تشغله على طول | [Purify-win64.zip](https://github.com/MohmmedRad/Purify/releases/latest/download/Purify-win64.zip) |
| **السورس كود** | تبي تعدّل عليه أو تبنيه بنفسك | [Purify-source.zip](https://github.com/MohmmedRad/Purify/releases/latest/download/Purify-source.zip) |

حمّل واحد منهم بس. إذا ما تعرف تبرمج، خذ البرنامج الجاهز.

## تشغيل البرنامج الجاهز

**يحتاج:**

- ويندوز 10 أو 11، نسخة 64 بت
- ديسكورد فونكس (Discord Phoenix)، والديسكورد العادي ما يشتغل معه
- مايك أو كرت صوت ستيريو. لو المايك مونو، الصوت يطلع نفسه في الجهتين

ما يحتاج تثبيت أي برنامج ثاني.

**الخطوات:**

1. حمّل `Purify-win64.zip`.
2. كلك يمين على الملف ثم **Extract All**. لا تشغّله من داخل الملف المضغوط.
3. شغّل `install.bat` ووافق على طلب الصلاحيات.
4. اقفل الديسكورد بالكامل: كلك يمين على أيقونته جنب الساعة ثم **Quit Discord**.
5. افتح الديسكورد وادخل روم صوتي. بيطلع لك المنيو داخله.

بعدها يشتغل لحاله مع الويندوز.

ممكن الويندوز يطلع لك تحذير، لأن البرنامج غير موقّع ويشتغل داخل الديسكورد. السورس كامل هنا لو تبي تراجعه أو تبنيه بنفسك.

## إعدادات الصوت

عشان يطلع صوتك ستيريو فعلًا:

**في الويندوز:** افتح `mmsys.cpl`، ثم Recording، ثم خصائص المايك، ثم Advanced، واختر **2 channel, 48000 Hz**.

**في الديسكورد** (Voice & Video):

- `Noise Suppression: None`
- `Echo Cancellation: Off`
- `Automatic Gain Control: Off`

## التحكم

| الحركة | وش تسوي |
|---|---|
| `Alt+Shift+S` | تخفي المنيو أو تظهره |
| ضغطة على العنوان | تصغّر المنيو أو تكبّره |
| سحب العنوان | يحرّك المنيو |
| ضغطتين على أي شريط | ترجعه للوضع الافتراضي |
| ضغطة على `Channels` | تطفي الستيريو أو تشغّله، وبعدها اطلع من الروم وارجع |

## تشغيل السورس

**يحتاج:**

- ويندوز 64 بت
- [Rust](https://rustup.rs) إصدار 1.85 أو أحدث
- Visual Studio Build Tools مع خيار **Desktop development with C++** (مثبّت Rust يعرضه عليك)

**الخطوات:**

1. حمّل `Purify-source.zip` وفك الضغط، أو انسخ الريبو:

   ```powershell
   git clone https://github.com/MohmmedRad/Purify.git
   ```

2. افتح PowerShell داخل المجلد وابنِ البرنامج:

   ```powershell
   cargo build --release --workspace
   ```

3. ركّبه:

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\install.ps1
   ```

4. اقفل الديسكورد بالكامل وافتحه.

الملفات الناتجة تلقاها في `target\release`، وهي `Purify.exe` و`purify_hook.dll`.

لتشغيل الاختبارات: `cargo test --workspace`

## التحديث

إذا نزل إصدار جديد يطلع لك تنبيه في المنيو. شغّل `update.bat` من مجلد التركيب `%LocalAppData%\Purify`، وإعداداتك تبقى.

## الحذف

من المجلد اللي فكّيت فيه الضغط:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1 -Uninstall
```

## لو صار خلل

- **المنيو ما يطلع:** اضغط `Alt+Shift+S`، وتأكد إنك قفلت الديسكورد بالكامل وفتحته.
- **مكتوب `Dual mono`:** المايك شغال على قناة وحدة. راجع إعدادات الصوت فوق.
- **توقف بعد تحديث الديسكورد:** انتظر إصدار جديد هنا، أو افتح Issue واكتب رقم إصدار الديسكورد.

## تنبيه

الديسكورد ما يدعم هذا النوع من البرامج رسميًا، فالاستخدام على مسؤوليتك.

الرخصة: [MIT](LICENSE)

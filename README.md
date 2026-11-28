# Persian Dictation — تایپ صوتی فارسی

برنامه کوچک ویندوزی (Python) که با کلید میانبر صدا را ضبط می‌کند. صدا با API هرمز (`elevenlabs/scribe-v2`) به متن فارسی تبدیل می‌شود. کلمه‌های لاتین با `google/gemini-3.1-flash-lite` به خط فارسی برمی‌گردند. متن هر جا که مکان‌نما باشد چسبانده می‌شود. برنامه آیکونی کنار ساعت دارد و یک پنجره تنظیمات.

## نصب

```powershell
pip install -r requirements.txt
copy config.example.json config.json
```

کلید API هرمز را در `config.json` در `api_key` بگذارید. می‌توانید آن را از پنجره تنظیمات هم وارد کنید (راست‌کلیک روی آیکون).

`config.json` کلید API را دارد و در گیت ثبت نمی‌شود.

## اجرا

```powershell
pythonw dictation.py
```

یا `run.bat` برای اجرا با پنجره کنسول (عیب‌یابی).

## استفاده

`Ctrl+Alt+Space` ضبط را شروع می‌کند. با زدن دوباره، صدا تبدیل و متن چسبانده می‌شود.

جزئیات کار، تصمیم‌ها و نصب روی این کامپیوتر: [SUMMARY.md](SUMMARY.md)

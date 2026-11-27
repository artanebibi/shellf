# 027 Text fields keep secrets off the clipboard and out of the IME

- **Context:** Every M0 text field holds a master password or recovery-key words. Windows clipboard history and cloud clipboard can keep copies (decision 006), and the IME can read field text.
- **Decision:** Fields keep their text in zeroizing buffers that are never grown in place. No field offers copy or cut; paste works. Masked fields draw bullets and show the IME only bullets. Log files are named by UTC start time (`shellf-YYYYMMDD-HHMMSS.log`), 10 kept.
- **Why:** Copies of secrets outside our zeroized memory are the hardest to wipe. UTC names sort correctly across time-zone and daylight-saving changes.

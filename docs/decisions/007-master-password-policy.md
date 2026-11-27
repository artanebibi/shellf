# 007 Master password policy

- **Context:** Spec F9 asks for a strength meter but sets no minimum. The password protects SSH keys against offline guessing.
- **Decision:** At least 12 characters and a zxcvbn score of 3 ("Good") or more. The meter shows Very weak / Weak / Fair / Good / Strong with zxcvbn's tips.
- **Why:** "Secure first". It matches common password-manager minimums. A short sentence or a few random words passes easily.

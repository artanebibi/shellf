# Recovery key word list

`eff_large_wordlist.txt` is the **EFF Large Wordlist** for passphrases (7,776 words, one per
dice roll `11111`–`66666`), downloaded unchanged on 27 Nov 2026 from
<https://www.eff.org/files/2016/07/18/eff_large_wordlist.txt>.

- SHA-256: `addd35536511597a02fa0a9ff1e5284677b8883b83e986e43f15a3db996b903e`
- Author: Electronic Frontier Foundation (EFF).
- Licence: Creative Commons Attribution 4.0 International (CC BY 4.0), per EFF's copyright
  policy (<https://www.eff.org/copyright>): "Any and all original material on the EFF website
  may be freely distributed at will under the Creative Commons Attribution 4.0 International
  License". Hard rule 9 allows CC BY data with credit on the About screen; the credit text is
  `shellf_vault::recovery::WORD_LIST_CREDIT`.

12 words chosen uniformly from 7,776 give 12 × log2(7776) ≈ 155 bits, matching the spec's
"about 150 bits".

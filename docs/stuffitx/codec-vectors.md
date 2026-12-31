# StuffIt X codec test vectors

For `codecs.md` and `brimstone.md`. "Packed" is the complete packed data of one
data element (all blocks joined), including parameter bytes and end mark, in
hexadecimal. A decoder running to the end mark must produce the plain bytes and
use every packed byte.

All streams were made by an encoder written for these documents. Each was decoded by two separate
decoders of ours. `unar` 1.10.7 agrees on all but X1, where its handling of mode 0 fails
(`codecs.md` section 14).

## 1. Plain data

Generated inputs, so that they need not be printed. The generator: x starts at the seed (1 if
not given). Each step: x = (x × 1103515245 + 12345) mod 2^31, and the result of the step is
floor(x / 2^16).

- **W(n, seed)**: for each step append the word with number (result mod 8) of this list: 0 `the␠`,
  1 `quick␠`, 2 `brown␠`, 3 `fox␠`, 4 `jumps,␠`, 5 `over␠`, 6 `lazy␠`, 7 `dog.` + line feed (␠ is one
  space). Cut to n bytes.
- **N(n, seed)**: n bytes, each result mod 256.
- **K(n, seed)**: n bytes, each the bitwise AND of two successive results mod 256.
- **D3 input**: for i = 0 to 39 the 10 bytes: letter 65 + (i mod 26), `1234`, digit 48 + (i mod 7),
  letter 97 + (5 i mod 26), `xyz`; then 300 zero bytes, `Q`, 600 zero bytes.
- **B4 input**: `a` followed by byte 128, 129, 130 (three pairs); six times `ab` `ac`; 60 times `ab`; `c`
  followed by byte 140 to 146 (seven pairs); six times `cb` `cc` `cd`; 60 times `cb`.

Check: W(40) is `lazy lazy quick fox fox fox brown fox ju` + …; N(16) = `c67e816b4bfbe2fb54f6bddf7c1ce187`; K(16) = `46014be2549d1c810110520766018818`.

## 2. Summary

| Vector | Method | Plain | Packed | CRC-32 of plain | Contents |
|---|---:|---:|---:|---|---|
| B0 | 0 | 0 | 7 | `00000000` | empty |
| B1 | 0 | 11 | 14 | `17EAF9B7` | worked example of `brimstone.md` |
| B2 | 0 | 1200 | 160 | `5DA88BFF` | W(1200), e = 13, M = 4: no restart |
| B3 | 0 | 1200 | 555 | `F1269B00` | W(500), N(200), 300 zero bytes, W(200, seed 9); e = 12, M = 4: 7 restarts, splits, rescaling, a context falling back to binary, the clamp of coder A |
| B4 | 0 | 320 | 49 | `23F59770` | B4 input; e = 16, M = 2: rescaling, dropped states, shrinking an array into a freed block |
| C0 | 1 | 0 | 2 | `00000000` | empty |
| C1 | 1 | 11 | 23 | `17EAF9B7` | `abracadabra`, S = 112 |
| C2 | 1 | 500 | 201 | `4969FA2A` | W(500) in blocks of 300 and 200, S = 253; run-flag rule |
| C3 | 1 | 801 | 210 | `58A499D6` | K(200), 400 zero bytes, `A`, 200 zero bytes |
| D0 | 2 | 0 | 7 | `00000000` | empty |
| D1 | 2 | 11 | 16 | `17EAF9B7` | one match |
| D2 | 2 | 700 | 181 | `5C7F6F73` | W(700), distances up to 503 |
| D3 | 2 | 1301 | 164 | `BCADEFC5` | D3 input; long repeats with D0, D1 and D2, lengths up to 272 |
| D4 | 2 | 300 | 163 | `E02E024E` | N(300, seed 7) with each byte mod 4: single repeated bytes, D1 to D3 |
| I1 | 6 | 11 | 25 | `17EAF9B7` | BWT, plain |
| I2 | 6 | 600 | 211 | `D0421579` | W(600) in blocks of 400 and 200; BWT, plain |
| I3 | 6 | 600 | 146 | `D0421579` | W(600); BWT, adaptive |
| I4 | 6 | 600 | 144 | `D0421579` | W(600); ST4, plain |
| I5 | 6 | 860 | 179 | `DA1A2699` | W(300), 500 zero bytes, K(60); ST4, adaptive, unusual parameters 3 5 7 2 3 4 5 6 1 |
| I6 | 6 | 11 | 20 | `17EAF9B7` | raw block |
| I7 | 6 | 640 | 717 | `DE814A5D` | N(640); BWT, adaptive |
| M1 | 3 | 700 | 179 | `5C7F6F73` | W(700), dynamic block |
| M2 | 3 | 44 | 15 | `EFFE87EB` | `abracadabra` four times, fixed block |
| M3 | 3 | 11 | 17 | `17EAF9B7` | stored block |
| S1 | 5 | 11 | 14 | `17EAF9B7` | K = B4 |
| X1 | 4 | 766 | 312 | `2F12078C` | W(200, seed 3) by Cyanide, W(300, seed 4) by Darkhorse, `stored` by mode 0, W(260, seed 5) by Brimstone |

I1, D1, B1, C1, I6, M3 and S1 all give `abracadabra`.

## 3. Packed data

**B0**

```text
1408ffae647200
```

**B1**

```text
1408c3a0a685c79df3175a9c4800
```

**B2**

```text
0d04ca9c09bc386c459f818ca4579f73320c02aaf478f6fd84540cad86cd92b2
f7d885151199e6f206735c1b3f635888f7d23379466393b1756a87dd4174f9ce
6d8c5984681ca68f75268cc9d45e4ea220f39f2e56e55dc278b4f20740249858
2ab8f8c6ad5407c3eea31237a1e5defaeff800bdfea38b877f4066381c5cea15
88116b0a13cc48ddaa73f03d6c797e025c8c226d1b7be214b861fdf69776f600
```

**B3**

```text
0c04ca9c09bc386c459f818ca4579f73320c02aaf478f6fd84540cad86cd92b2
f7d885151199e6f206735c1b3f635888f7d2337ad9a8cb201ac7fd1089cb75aa
fff690f86465c718fd1f211a44b9bb87d26e0a1dfecaddd0015e6dc3124894dc
73653c25c687acf202b8d81d31d0d84f4134ed0d33387ebeb5fe7dc7bd78d333
2c713bd7b47d1159a3dfea589fa991db2d849680a3d5223ef4e25de270d5d635
e561f88005ccbd241aea8629efddf10c18621aa6fc465db072d2cdf61cb71edb
6e524a73560af3f08d15ce03221b225a6768944461e9674241c43c201f2af08f
e245b3145ed1de1b2752cf9d653c8cc5150a207899060b1f3e5b8f79510bea37
819393109394f27bccfee598419a4d415f13321c7ef21d29077160a95fdfff30
ade8ba7978c2e2a9e8be7cf38ccacb0ad1475516d0d62c8994c7e9e0107a5728
f885bcabdc9575582bf29a16ed06cfada7362be0bba61f5686729bc9a44fdb4b
8c802f3dca75ecfa6987c286868ee8781313f24d5aa4e20cb49f94a93e3b46f0
5843c91e381a3631fc29974c9dcd8e07f4a79e0a1e995d05ce7bdd2613bbd346
05694a475b13a989bf4a7a6d71eff863887b5f7931709d094c67bdb3d0a69290
b545f8c941c382a2de4d265be6b4d57c5e45586de3fb1a2a53c034779d2e1daf
b1457fbf426b1baaeabe2c0417235727c089742086bc64f5ec6fc296d137f8f0
6acf2eadf2b64ccf147195f69fc58c2b46652ee2413bd51f1d6ae188b050fca0
bfce7c309f50b7256e0000
```

**B4**

```text
1002953ee43952029b78ba92f45e005e9b45f7d46abfccd83f0c7df4c92548ab
a527370c9b8c05cbf6d1b815e019296800
```

**C0**

```text
14ff
```

**C1**

```text
14770000000b0000000270000a21f7088192f1841200ff
```

**C2**

```text
14770000012c000000a0fd134c6c4dd7a1b71ac3d6fd75d0eb4e2bcbb39a75e4
8f3271726a83b94048b4a16aa4c7ee3d56ac32e2c9b92f35f4808f6100a34d73
294dc0b37fccb60cc6ab6f3aa118682306113bf0f35d49ed8533d54d708fcd87
0377bc874373c3cd68f189d177000000c800000032fd134c4868b5ff77b88dad
796072065903457124888f3b2524c590db25f9e622f8534c86a426050c900bd9
32298fbb86b7871adeb56cdbb87442b6a1b08c99204bffc8221d6e29b33dc988
2dc8c13f817641baff
```

**C3**

```text
147700000321000002d9e007725c81c0cc419439a92c504965b88697990a440d
df9388bc7e98102c60b23db6b27a7364ef3f448304d63bdb2ac7842e61b8c152
428d36247ca7e6e0bcdf5b5a8180aa9aa1406157de7517dcc4b0aa0a3001110c
3968c6d159b6fcfc679f7cb7f5c4332c21dca75e137f9ad3e68a03ea2f0a2177
827bf465960c8f3aca8027bdc359ecec109778b7f6fa7edfab29de8a441f45c6
13049c4a097f7d5f1e4a04dc203caff3e8dc529e29b30248bb5d6a823c7bb08f
a5879672fc95e9f2dd3edbaef40fea0000ff
```

**D0**

```text
1400bfdff80000
```

**D1**

```text
1400309886aa7419eed13a15cbd62800
```

**D2**

```text
1400361847bc061cefbf1cd043b5d66c2def37fbe7b81af694e548dd0e93364b
105f76f8fc93f2c835b0686607b741fa7b00ab1f76ce0976fc8656a772222816
5d6a1c86d7d78bd41dfbcdcbe62214536dcceb89b503650329670c4130de674c
0f7a658129f83eb2de1000ca2d4a06ae9166aef201e673be114a4b325daf9fa2
4094af260393c31f2b1faf24871336c587b2209c2087b38f04a514e41d3c31d9
83edbe4772697b689d19c8819cb87c9c45ffdf0000
```

**D3**

```text
1400208c3e435b705f9b21a6a595d72d24539c34dea7d213d77960d195b6d1de
06b7f8499ba2652698a36854ed9befc07f05160d49ad94b9496256dc01c6d020
7a34dd358f39fc6f820ff17c4826c0a8f35fda4f0534db522f21bb7303c5fb9b
3f291b4926500af55049e8b26814fbbae99f1c89a085c0d77323768f1bf99dc8
1a3fd2603084cf779c5b241ae7c3558f92eaa9d8cc34abfe5675d79729aee325
07a64200
```

**D4**

```text
14000000c400c804ffcb1cfefe3f576975d9a37e9941f74496e1760e62c68692
a5eb2baf49f15c3239a07a56385b7edac1cec094199c0b6bd97294f3c184ff9c
2700082e06022bc5c9ae9b9cf6b5b96010ebdfd605bade865b57fabaf438c9c1
1336c522259d2e36c24ea34d3041fe56500c529c5304654e3f8562f4ef91c58b
bb71fc42129fda41e65ad707c192c4fa70c5377f63805e15c3f60f214dc8ceb4
0ce900
```

**I1**

```text
ec7b59f39e6b06620d00fec1cb39da114baf25637984fc0001
```

**I2**

```text
ec7b59f39e6b062eb2cf1b00fcce99364fedc779d5fa4eb2eda98498ac621315
55056665c562f830f9f3b9dcf1beac6285d40e4cc229cba12e6ff98bce8d6f1f
0539c2728ddba91ebcaea6065f5a46b5ef1bbc1dd35a7ecf4cc6ff2ac019afae
780354b444d5ddcf9ce20bb8f1704d500c58b0417d2db8b3e5262ed93b0600fc
cbd3b059197d06087fa2dfbd2687ae351c55cf9262fef4fe92469bfc32a1c60a
4a7915a710e9b9f8b700236a9f894f670a74528594a37ae343034a344c49e0f7
c238a45115bfbcdf50b860039b6cde51190001
```

**I3**

```text
ee7b59f39e6b065e96861400fccee1707928cd2e97827ff90978bdaddca0a3f4
3b6c5e05c265723fa2cb817b6efbfea11e35035858443bc36757e6146e316a49
9d08e18b01e0db17925b4fc9625c1357e9756b66f2265c0958f53209897d58bd
de491a798b6ae7fb097e0f6e9f0dc6f5feddbb967384b3d899a588423bd5fb15
616b71a1bb1b6715385070340f9999610001
```

**I4**

```text
ed7b59f39e6b065e967eb70100fea1cd2cb5f8f95c1ad441a736878688f2638f
a339c97b835b62d8e400fac89859e3b003e1b2d3edaf9e5da346a4c6f0872e62
65e9a5c68bfda46f6e9cca3cb89d8ac73cd82449b8b99973052de624db64dfe5
4137d105fc4231b2d25923b58eade015ea96f6906d25dba5e029a14c04c71ad5
82377cefc3ff1537a14c9e7ff59d8401
```

**I5**

```text
63868d35ef047e5dbb0c0100fffdc6fdffb51cba23e254012c2145ff591f30c2
124354576b922f960c684d5145c01fb3b747e1f6f7bff0eb46a5aa8e45146388
b282025f19c0b83a2c603a993b2b5f808972ce2b047ca2edb7268f47de26fbcb
b008bb5ad3788b5bb8f00908ac832453aed0dcc2da3dffd52ee382d188433651
0329f1dcd52c303a56308b5183543f1c0cf7cea6dafc85212456860731e94c32
0e2a22d13cda4beea655a1c7c702d0b0380301
```

**I6**

```text
ec7b59f39e6b06e2616272616361646162726101
```

**I7**

```text
ee7b59f39e6b0616a80d0800edf7ea2ff0570d4deb4c1da738bfeda7dec81480
52f64f572541af099df49fd603eded189b2125887e37b0919f3fc9115b399504
ece7a39a96e779d05b8365e42873f86f23eb84535a9ec2ffb07751f03d8460c0
9fc174094379c1c05c6e9ac1d61286d767ec0525854f1f452f4a0879712a9c2f
a343f83a0dae0453c6a4bd2fbd502842a640b3f3dfeac4e822366676c92927cd
ed4ee880c4bd955ede944ba40dab71bb156a4722a8e6d94cc493613fb194dbe4
ac086b64a2ff9679242cb1a30a86ff0823decb785486888a5beb70c169a26e8a
5158371f1149de6177c23915edcc28301a65d3f8c5c66ad0b26a2d4c932aec3e
5ab457f873417d0ceea41c2a986cbf16728e474e2fd711cad07ab4822e741b73
850a982368d79fcfd59e73bcbb45f032b4f4d219947a45d57f738c14efd3c69b
48115d75a14b2f02e302430fff05f07f27f2e7b4af1cb52d2cbc149b636e290f
c7d3cbac7001c9f0256f65b484029361c399d4bf276fde41c99ea423e6a7a4aa
0217b830e282413edc208f1291e07371f7308bae1eff84b0574fe4e9c0ebcaba
631cc85a8625dfacdc9593ed9f8d52270216ef650bb76a90f8617d2d5ee9b9b8
e858ed8249d271102d44eb7a233c8ff1f61a5475d1a2a9065e20e9a203e4f206
e909b98a86fdfade46fc101e0af9d28dfdb3e3069772c554694fcbfaf2b06eb9
1150f7bfa08ad43d13d808f650abb7b81786a829e364d0a81ee9bc4777c85afb
a954693b4b5752b7a23293472f67b687fe241b56565acb8946dfc95bec3832fc
ce5d1aaa10aa1cb744d3f70a1e91ccad271e0884add39d62a0c6c95111d93425
cd4ef1ccaad57ad090f45767ca87f081174f0428484c2a1d69a7271f5b3a9092
d42d54f63ef5ac831b208e08af280691c2c61e94f2ea5f4f21f5db2e14105f6a
b1824e681f213ac4d02544b821c35e6297edaff57e53376aaab79db98efe96e0
62bae8216b5dac3ad802e90001
```

**M1**

```text
0f6591b22c044218f6ef293880cf3bb98c2b8a8e8edbe91d5224a1f34129a54d
d2362ebf9f10b3b90d87f5296cd3bb9e559f5e1778c7e17cbdcf2d2f3dbb3e6c
d26e312bd172593d3e266eac2c86892f1afc48ba253df65d8b6d6124b71221c9
72a4a85cd44b2ec4586f7602c004ea1795d2a583af123318b8603c96bd75b630
4dcf2824b36c2a63e793794455a5ac8ec5a52711f317a903767325b904dd2a3c
846cbdf072a58d1cc111ada4f44d53d158f903
```

**M2**

```text
0f4b4c2a4a4c4e4c49045289849800
```

**M3**

```text
0f010b00f4ff6162726163616461627261
```

**S1**

```text
8124b4109467a1d8779d9326b008
```

**X1**

```text
7702000000c81477000000c80000004a780c19fd54318ff0addb1f2b113d638c
3d89d83cc4f55d9a176b6d6cfc09590e122a018e98dda34edc7eac73e302f1c6
585874dde26ed654dbe973e0b954e8e66ba0a361171daa13153da675bd5560ff
77010000012c1400389d4555845d65e430b90e148b775921d4526233da4eb6bb
633fdeaec51c3dbbbf4c41b904f4c4017dcf8639bef293d11c7d13e9dce6b203
ae62d142c8c7d04981b3db8d0ef90bc5db9c5c6e22723532c977bd3164ad7efe
ffe616536cb9d2c9fea7cda368780420b9e496ab971c17e57ece980077000000
000673746f7265647703000001041408c5939d272522cae9ae721c4ef4639801
96b9cdf3a82e3ba7ccd4ad7bf5d36420d93d2acfa120901243442fe846f0d960
2fb5d5bb4c4c28752622335c534c19247c61be5ffdd420ff
```

## 4. Must be rejected

| Input | Reason |
|---|---|
| Any vector with its last byte removed, read to the end mark | end of data |
| Method 0, `14 01 …` | order below 2 |
| Method 1, C1 with start row `00 00 00 0B` | start row outside the block |
| Method 1, `14 78` | bad block mark |
| Method 1, `14 77 FF FF FF FF …` with a small U | block larger than the output |
| Method 3, M3 with W = `10` | window not supported |
| Method 3, a dynamic block using distance code 30 | no such distance |
| Method 4, `77 04 …` | bad mode |
| Method 4, X1 with the first length changed to 201 | sub-block length differs |

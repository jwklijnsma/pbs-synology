# Install

## Option A: Package Center source (gets updates)

1. **Package Center › Settings › General**: set *Trust Level* to **Any publisher**.
2. **Package Center › Settings › Package Sources › Add**. Use the URL for your DSM version and CPU:

   | | DSM 7 | DSM 6 |
   |---|---|---|
   | armv7 (DS1515) | `https://jwklijnsma.github.io/pbs-synology/dsm7/armv7/` | `https://jwklijnsma.github.io/pbs-synology/dsm6/armv7/` |
   | x86_64 (DS1515+) | `https://jwklijnsma.github.io/pbs-synology/dsm7/x86_64/` | `https://jwklijnsma.github.io/pbs-synology/dsm6/x86_64/` |
   | i686 | `https://jwklijnsma.github.io/pbs-synology/dsm7/i686/` | `https://jwklijnsma.github.io/pbs-synology/dsm6/i686/` |
   | armv8 | `https://jwklijnsma.github.io/pbs-synology/dsm7/armv8/` | `https://jwklijnsma.github.io/pbs-synology/dsm6/armv8/` |

3. Install **PBS Agent** from the *Community* tab.

## Option B: Manual install

Download the `.spk` from [Releases](https://github.com/jwklijnsma/pbs-synology/releases), for example `PBSAgent-armv7-0.1.0-12-dsm7.spk` for a DS1515 on DSM 7. Then use **Package Center › Manual Install**.

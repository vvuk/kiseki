---
# ksk-er11
title: 'kiseki-device call on a deployed printer host fails: schema-out/*.json not deployed'
status: todo
type: bug
priority: low
created_at: 2026-12-06T03:02:30Z
updated_at: 2026-12-06T03:02:30Z
---

Found by hwtest 268 (ksk-yods), 2026-12-05: on bigfoot (~/kiseki/current, deploy tyquopzu-2669635c) `./bin/kiseki-device --can can0 --id trident-ebb36-t1 call kiseki/system/info` fails with 'schema: schema-out/kiseki-schema-89ea81567768662c.json: No such file or directory (os error 2)'. scripts/deploy.sh does not copy the schema JSON that `call` reads, so the hwtests that use `kiseki-device ... call` cannot run on the Trident. Either deploy the schema or embed it in kiseki-device.

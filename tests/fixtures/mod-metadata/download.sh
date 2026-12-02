#!/bin/bash
# Re-fetch the real mod jars the metadata fixtures were extracted from
# (fabric-api 0.166.2+26.3, Quilted Fabric API 7.7.0+0.92.2-1.20.1,
# cloth-config 11.1.136-forge). Not committed (size); the extracted
# metadata files are the versioned fixtures.
set -euo pipefail
cd "$(dirname "$0")"
[ -f fabric-api.jar ]      || curl -sSfL -o fabric-api.jar "https://cdn.modrinth.com/data/P7dR8mSH/versions/Zns5SSRA/fabric-api-0.166.2+26.3.jar"
[ -f qfapi.jar ]            || curl -sSfL -o qfapi.jar "https://cdn.modrinth.com/data/qvIfYCYJ/versions/s8dfz9Xa/qfapi-7.7.0_qsl-6.3.0_fapi-0.92.2_mc-1.20.1.jar"
[ -f cloth-forge.jar ]      || curl -sSfL -o cloth-forge.jar "https://cdn.modrinth.com/data/9s6osm5g/versions/t8TXrZvZ/cloth-config-11.1.136-forge.jar"

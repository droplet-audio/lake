#!/bin/sh
# Lake hook example (on-memory): read the event, add a tag and a property.
# Install: copy into ~/Lake/hooks/on-memory/ and make it executable.
# Exit 0 with JSON on stdout to merge fields; exit 2 to veto the export.
cat > /dev/null            # the event JSON is on stdin; we do not need it here
printf '%s' '{"tags":["from-hook"],"properties":{"reviewed":"no"}}'

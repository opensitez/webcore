# AVIF Auxiliary Alpha Regression

`avif-three-channel-alpha.avif` is the unchanged 1957-byte cached response for
`https://s.alicdn.com/@img/imgextra/i1/O1CN01EuTBeU1Sqzg5ijup0_!!6000000002299-2-tps-198-64.png`,
observed on `https://www.alibaba.com/factory/index.html` on 2026-10-11.
Although its URL ends in `.png`, its container is AVIF. Both primary and alpha
items declare three 8-bit channels, with matching 198-by-64 dimensions.

This exercises compatibility with non-monochrome auxiliary alpha, not compliant
AVIF encoding: AVIF 1.2 section 4.1 requires monochrome auxiliary items.
Decoding uses only the alpha item's full-resolution luma plane.

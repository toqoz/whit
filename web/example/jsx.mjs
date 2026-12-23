// tsc checks the Solid view and leaves its JSX for Solid's own compiler.
import { readFileSync, writeFileSync } from 'node:fs'
import { transform } from '@solidjs/compiler'

const filename = 'dist/example/solid.jsx'
const { code } = transform(readFileSync(filename, 'utf8'), { filename })
writeFileSync('dist/example/solid.js', code)

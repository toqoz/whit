import * as lit from './lit.js'
import { openProduct } from './product.js'
import * as solid from './solid.js'

const status = document.querySelector<HTMLElement>('#status')!
try {
  const tea = await openProduct('../dist/product.wasm')
  lit.mount(tea, document.querySelector<HTMLElement>('#lit')!)
  solid.mount(tea, document.querySelector<HTMLElement>('#solid')!)
  status.remove()
} catch (error) {
  status.textContent = 'Could not open the product.'
  throw error
}

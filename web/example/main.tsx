import { render } from '@solidjs/web'
import * as lit from './lit.js'
import { openProduct } from './product.js'
import wasm from './product.wasm?url'
import * as solid from './solid.js'

const status = document.querySelector('#status')!
try {
  const tea = await openProduct(wasm)

  const view = new lit.ProductView()
  view.product = tea
  document.querySelector('#lit')!.append(view)

  render(() => <solid.ProductView product={tea} />, document.querySelector('#solid')!)
  status.remove()
} catch (error) {
  status.textContent = 'Could not open the product.'
  throw error
}

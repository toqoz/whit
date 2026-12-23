import { html, LitElement, nothing, render } from 'lit'
import { snapshotSource } from '../whit-web.js'
import { observe } from '../whit-lit.js'

interface ProductExports {
  adjust(by: number): void
  sequence(): bigint
  quantity(): number
  subtotal(): number
}

function product(rust: ProductExports) {
  // The calls are synchronous on one thread. Rendering reads only the JS snapshot.
  const read = () => Object.freeze({
    sequence: rust.sequence(),
    quantity: rust.quantity(),
    subtotal: rust.subtotal()
  })
  const { source, accept } = snapshotSource(read(), s => s.sequence)
  return {
    ...source,
    adjust(by: number) {
      rust.adjust(by)
      accept(read())
    }
  }
}

function total(cents: number) {
  return html`<output>Total: $${(cents / 100).toFixed(2)}</output>`
}

class ProductView extends LitElement {
  static override properties = {
    product: { attribute: false },
    expanded: { state: true }
  }
  declare product: ReturnType<typeof product>
  declare expanded: boolean
  readonly item = observe(this, () => this.product)

  constructor() {
    super()
    this.expanded = false
  }

  override render() {
    const s = this.item.value
    return html`
      Tea × ${s.quantity}
      <button @click=${() => this.product.adjust(-1)}>Remove</button>
      <button @click=${() => this.product.adjust(1)}>Add</button>
      <button aria-expanded=${this.expanded}
        @click=${() => { this.expanded = !this.expanded }}>Details</button>
      ${this.expanded ? total(s.subtotal) : nothing}
    `
  }
}
customElements.define('product-view', ProductView)

const root = document.querySelector('main')!
try {
  const { instance } = await WebAssembly.instantiateStreaming(fetch('../dist/product.wasm'))
  const tea = product(instance.exports as unknown as ProductExports)
  render(html`<product-view .product=${tea}></product-view>`, root)
} catch (error) {
  root.textContent = 'Could not open the product.'
  throw error
}

import { html, LitElement, nothing, render } from 'lit'
import { observe } from '../whit-lit.js'
import { dollars, type Product } from './product.js'

function total(cents: number) {
  return html`<output>Total: ${dollars(cents)}</output>`
}

class ProductView extends LitElement {
  static override properties = {
    product: { attribute: false },
    expanded: { state: true }
  }
  declare product: Product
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

export function mount(product: Product, root: HTMLElement) {
  render(html`<product-view .product=${product}></product-view>`, root)
}

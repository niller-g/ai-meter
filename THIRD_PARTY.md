# Third-party assets and references

## Provider logos

The bundled Claude and OpenAI logo geometry comes from the maintained [Lobe Icons](https://github.com/lobehub/lobe-icons) collection, revision `8064bdc847be0a94c956c00440eb67586af2871f`:

- [Claude source SVG](https://github.com/lobehub/lobe-icons/blob/8064bdc847be0a94c956c00440eb67586af2871f/packages/static-svg/icons/claude.svg) → `extension/icons/claude-symbolic.svg`
- [OpenAI source SVG](https://github.com/lobehub/lobe-icons/blob/8064bdc847be0a94c956c00440eb67586af2871f/packages/static-svg/icons/openai.svg) → `extension/icons/openai-symbolic.svg`

The path geometry is unchanged. SVG dimensions are normalized to 24 pixels and the fill is black so GNOME's symbolic icon loader can apply the panel foreground color. Web-only layout styles are removed.

Claude and its logo belong to Anthropic, PBC. OpenAI and its logo belong to OpenAI. They identify the corresponding service readings; AI Meter is an independent project and is not endorsed by either provider. The icon collection's software license does not grant trademark rights. See [Anthropic trademark guidelines](https://www.anthropic.com/legal/trademark-guidelines) and [OpenAI brand guidelines](https://openai.com/brand/).

### Lobe Icons license

MIT License

Copyright (c) 2023 LobeHub

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Usage endpoint reference

[CodeZeno/Claude-Code-Usage-Monitor](https://github.com/CodeZeno/Claude-Code-Usage-Monitor), an MIT-licensed project, was used as a reference for provider endpoints, request headers, and response fields. AI Meter implements its own collector and GNOME interface.

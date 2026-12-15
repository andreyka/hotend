# Licence texts kept for the installer's licences folder

The installer's licence folder includes these notices for components whose wheels omit
them. The five libraries inside `cadquery-ocp-novtk` use texts obtained from their projects
on 2026-12-07. The Z3 notice comes from the source archive for the pinned release. The
table records the original hashes and any formatting changes. The words are unchanged.

| File | Library | Licence | Taken from | SHA-256 as fetched |
| --- | --- | --- | --- | --- |
| `FreeImage-3.17.0.txt` | FreeImage 3.17.0 | FreeImage Public License 1.0 (the project offers it beside the GPL; Hotend uses FreeImage under this one) | `license-fi.txt` in the trunk of the project's repository, https://sourceforge.net/p/freeimage/svn/HEAD/tree/FreeImage/trunk/license-fi.txt (carriage returns removed) | `0bb9a3123297c73ae6e19c70459fb0e58f313f67ca63176fd43f8e77668b8243` |
| `LibRaw-0.19.5.txt` | LibRaw 0.19.5 | LGPL 2.1 (the project offers it beside the CDDL 1.0) | `LICENSE.LGPL` at tag `0.19.5`, https://github.com/LibRaw/LibRaw (page breaks made line feeds) | `eea173a556abac0370461e57e12aab266894ea6be3874c2be05fd87871f75449` |
| `JasPer-2.0.14.txt` | JasPer 2.0.14 | JasPer License 2.0 | `LICENSE` at tag `version-2.0.14`, https://github.com/jasper-software/jasper | `4ad1bb42aff888c4403d792e6e2c5f1716d6c279fea70b296333c9d577d30b81` |
| `jxrlib-1.1.txt` | jxrlib 1.1 | BSD 2-clause | `LICENSE`, https://github.com/4creators/jxrlib | `c5f651028d89cdc3b3825d6571deebb58b6081c2465a3d061d8a8e1263de8ca4` |
| `Z3-5.5.0.0.txt` | z3-solver 5.5.0.0 | MIT | `core/LICENSE.txt` in the [PyPI source archive](https://pypi.org/project/z3-solver/5.5.0.0/#files) on 2026-12-14. Verified the archive against `python/uv.lock`. Removed trailing whitespace and added a final line feed. | `e617cad2ab9347e3129c2b171e87909332174e17961c5c3412d0799469111337` |
| `fmt-6.2.1.txt` | fmt 6.2.1 | MIT, with the project's exception for embedded parts | `LICENSE.rst` at tag `6.2.1`, https://github.com/fmtlib/fmt | `825c9324e70f8c839c8ba910543dd4a7daee243b86ef960594c11381a19980b8` |

`MIT.txt` and `BSD-2-Clause.txt` are the standard texts of those two licences without a
copyright line, for components whose package declares the licence and brings no file of it.
The fallback list names the copyright holders of each component that uses them.

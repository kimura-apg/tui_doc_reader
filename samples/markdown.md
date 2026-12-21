# Markdown サンプル

**太字**、*斜体*、~~取り消し線~~、`インラインコード`、[index へ戻る](index.md)。

## リスト

- 項目 A
  - 入れ子 B
    - 入れ子 C
- [x] 完了タスク
- [ ] 未完タスク

1. 手順1
2. 手順2

> 引用ブロック。
> 複数行にわたる引用です。

## 表

| 言語 | 用途 | 公式 |
|------|------|------|
| Rust | システム | [rust-lang.org](https://www.rust-lang.org) |
| Python | スクリプト | [python.org](https://www.python.org) |

## コードブロック

```rust
fn main() {
    let v: Vec<u32> = (1..=5).collect();
    println!("{:?}", v);
}
```

```python
def fib(n: int) -> int:
    return n if n < 2 else fib(n - 1) + fib(n - 2)
```

```json
{ "name": "sample", "tags": ["a", "b"], "ok": true }
```

---

長い日本語の段落です。端末幅に合わせて折り返され、単語の途中でも日本語は自然に改行されることを確認するための文章を、少し長めに書いています。

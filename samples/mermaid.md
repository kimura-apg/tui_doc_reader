# Mermaid サンプル

[index へ戻る](index.md)

## フローチャート

```mermaid
graph TD
    A[開始] --> B{入力OK?}
    B -->|はい| C(処理する)
    B -->|いいえ| D[エラー表示]
    C --> E[終了]
    D --> E
```

## シーケンス図

```mermaid
sequenceDiagram
    participant U as User
    participant S as Server
    U->>S: リクエスト
    S-->>U: レスポンス
    S->>S: ログ記録
```

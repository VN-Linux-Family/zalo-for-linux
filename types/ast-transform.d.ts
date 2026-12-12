import '../scripts/utils/ast-transform';

declare module '../scripts/utils/ast-transform' {
    export type SgNode = import('@ast-grep/napi').SgNode;
    export type SgEdit = import('@ast-grep/napi').Edit;
}

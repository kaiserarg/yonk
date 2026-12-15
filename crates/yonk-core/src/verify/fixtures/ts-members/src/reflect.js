// Calls a method by a name built at run time: may call any member.
export function callBuilt(obj, name) {
  return obj['to' + name]();
}

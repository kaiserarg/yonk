export function run(options: Options) {
  validateFlags(options);
  return start(options);
}

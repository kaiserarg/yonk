export function run(options: Options) {
  checkFormat(options);


  checkSilent(options);
  return start(options);
}

class Api {
  @get("/a")
  a(): string {
    return "a";
  }

  c(): string {
    return "c";
  }

  b(): string {
    return "b";
  }
}

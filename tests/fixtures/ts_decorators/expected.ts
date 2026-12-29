class Api {
  @get("/a")
  a(): string {
    return "a";
  }

  c(): string {
    return "c";
  }

  @get("/b")
  b(): string {
    return "b";
  }
}

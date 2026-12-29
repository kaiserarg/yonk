Chart.prototype.destroy = function(easingDecimal) {
  this.clear();
  Chart.pluginService.notifyPlugins('destroy', [this]);
  delete Chart.instances[this.id];
};
